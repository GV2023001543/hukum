# W=96 train.py <epochs> <out>: trains the last part of the name finder on the graphics card.
# feats and feats3 hold the descriptions made with pitches.onnx and describe.onnx.
import numpy as np,torch,glob,sys,time,os
seed=int(os.environ.get('SEED','4'));torch.manual_seed(seed);np.random.seed(seed);dev='cuda'
E=int(sys.argv[1]);OUT=sys.argv[2];W=int(os.environ.get('W','64'));NW=float(os.environ.get('NW','2.5'))
def cat(*ps):
    fs=[f for p in ps for f in sorted(glob.glob(p))];return torch.tensor(np.concatenate([np.load(f) for f in fs]).astype(np.float16)).to(dev) if fs else None
P={'name3':cat('feats3/name3_*.npy'),'name1':cat('feats3/name1_*.npy'),'real':cat('feats3/real_*.npy')};T={'trap3':cat('feats3/trap3_*.npy'),'trap1':cat('feats3/trap1_*.npy')}
P={k:v for k,v in P.items() if v is not None};T={k:v for k,v in T.items() if v is not None}
N=cat('feats/neg_*.npy','feats/neg2_*.npy','feats3/far_*.npy','feats3/far2_*.npy','feats3/idn_*.npy')
print({k:tuple(v.shape) for k,v in {**P,**T}.items()},'speech h',round(len(N)*.08/3600,1),flush=True)
class Net(torch.nn.Module):
    def __init__(s,w=W):
        super().__init__();n=torch.nn
        s.m=n.Parameter(torch.zeros(96),False);s.d=n.Parameter(torch.ones(96),False)
        s.c=n.Sequential(n.Conv1d(96,w,3,padding=1),n.BatchNorm1d(w),n.ReLU(),n.Dropout(.15),n.Conv1d(w,w,3,padding=1),n.BatchNorm1d(w),n.ReLU(),n.Dropout(.15))
        s.f=n.Sequential(n.Flatten(),n.Linear(w*16,64),n.ReLU(),n.Dropout(.3),n.Linear(64,1))
    def forward(s,x): return s.f(s.c(((x-s.m)/s.d).transpose(1,2)))[:,0]
net=Net();s0=N[::7].float();net.m.data=s0.mean(0).cpu();net.d.data=s0.std(0).cpu()+1e-3;del s0;net=net.to(dev);sd=net.d.data
off=torch.arange(16,device=dev)-16
def wins(k): return N[k[:,None]+off].float()
def pick(D,n,share):
    out=[]
    for (k,v),q in zip(D.items(),share):
        m=int(round(n*q));out.append(v[torch.randint(len(v),(m,),device=dev)].float())
    return torch.cat(out)
@torch.no_grad()
def scores():
    net.eval();return torch.cat([torch.sigmoid(net(wins(k))) for k in torch.arange(16,len(N),device=dev).split(16384)])
S=400;opt=torch.optim.AdamW(net.parameters(),1e-3,weight_decay=5e-2);sched=torch.optim.lr_scheduler.OneCycleLR(opt,2e-3,total_steps=E*S)
hard=torch.randint(16,len(N),(40000,),device=dev);avg=None;cnt=0
sp={1:[1],2:[.65,.35],3:[.55,.3,.15]}[len(P)];st=[.7,.3] if len(T)==2 else [1]
for e in range(E):
    net.train();t0=time.time()
    for _ in range(S):
        p=pick(P,512,sp);t=pick(T,320,st);n=wins(torch.randint(16,len(N),(720,),device=dev));h=wins(hard[torch.randint(len(hard),(480,),device=dev)])
        x=torch.cat([p,t,n,h]);np_=len(p);y=torch.zeros(len(x),device=dev);y[:np_]=1
        x=x+torch.randn_like(x)*sd*.1+torch.randn(len(x),1,96,device=dev)*sd*.1
        k=torch.randperm(np_,device=dev);m=torch.rand(np_,1,1,device=dev)*.3;x[:np_]=x[:np_]*(1-m)+x[:np_][k]*m
        l=torch.nn.functional.binary_cross_entropy_with_logits(net(x),y*.97+.005,reduction='none');w=torch.ones(len(x),device=dev);w[np_:]=NW;loss=(l*w).mean()
        opt.zero_grad();loss.backward();torch.nn.utils.clip_grad_norm_(net.parameters(),1.);opt.step();sched.step()
    f=scores();hard=torch.argsort(-f)[:30000]+16
    if e>=E-5:
        cnt+=1;d=net.state_dict();avg={k:v.clone().float() for k,v in d.items()} if avg is None else {k:avg[k]+d[k].float() for k in d}
    if e%5==4 or e<2: print(e,round(loss.item(),4),round(time.time()-t0,1),'s, above .5 per h: %.2f'%((f>.5).sum().item()/(len(N)*.08/3600)),flush=True)
torch.save({k:(v/cnt).to(net.state_dict()[k].dtype).cpu() for k,v in avg.items()},OUT)
