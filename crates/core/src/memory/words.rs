//! Words that the speech model does not know, such as names of people,
//! projects and tools. This repairs the text after the recognition. The
//! speech model itself does not change, and its files stay as they are.

use super::spelling;
use crate::intent::{is_edge, plain};

/// A word of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// Which memory it is, to count how often it helps.
    pub id: i64,
    /// What the speech model wrote for it. The same as `right` if nobody
    /// corrected anything and only the word is known.
    pub heard: String,
    pub right: String,
    /// For ordinary words, such as "cloud": where it was corrected. Each one
    /// is the word before it and the word after it.
    pub places: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repaired {
    pub text: String,
    pub used: Vec<i64>,
}

/// From here on a word sounds like one of the user's words.
const SOUNDS_LIKE: f64 = 0.8;
/// An ordinary English word is what the user said. Only two of them together,
/// such as "super base", can be one long name that was taken apart.
const SOUND_SAME_TOGETHER: f64 = 0.88;
const LONG: usize = 6;
/// Shorter words sound like too many others.
const LEAST: usize = 5;

/// Words after which a name ends.
const JOINTS: &[&str] = &[
    "and", "then", "on", "in", "for", "to", "please", "with", "app", "now", "from", "again",
];

/// One word of the text, and where it is.
struct Piece {
    from: usize,
    to: usize,
    plain: String,
}

fn pieces(text: &str) -> Vec<Piece> {
    let mut all = Vec::new();
    let mut from = None;
    for (at, letter) in text.char_indices().chain([(text.len(), ' ')]) {
        let inside = letter.is_alphanumeric() || "'\u{2019}-+#".contains(letter);
        match (inside, from) {
            (true, None) => from = Some(at),
            (false, Some(start)) => {
                let word = text[start..at].trim_matches(|c: char| "'\u{2019}-".contains(c));
                if !word.is_empty() {
                    let start = word.as_ptr() as usize - text.as_ptr() as usize;
                    all.push(Piece {
                        from: start,
                        to: start + word.len(),
                        plain: plain(word),
                    });
                }
                from = None;
            }
            _ => {}
        }
    }
    all
}

/// Is every word of it an ordinary English one? The list here is quick and
/// always there. The dictionary of Windows knows many more.
pub fn is_common(text: &str) -> bool {
    let all = pieces(text);
    let rare = all.iter().map(|piece| piece.plain.as_str());
    let rare: Vec<&str> = rare.filter(|word| !is_usual(word)).collect();
    rare.is_empty()
        || spelling::are_english(&rare).is_some_and(|english| english.into_iter().all(|yes| yes))
}

/// Words in a text that are in no dictionary, such as "Hukum" in "My project is
/// called Hukum". The speech model does not know them, but the user says them.
pub fn rare_names(text: &str) -> Vec<String> {
    let all = pieces(text).into_iter();
    all.map(|piece| &text[piece.from..piece.to])
        .filter(|word| word.chars().filter(|c| c.is_alphabetic()).count() >= LEAST)
        .filter(|word| !is_common(word))
        // Without a dictionary, only a capital letter tells.
        .filter(|word| {
            word.contains(char::is_uppercase) || spelling::are_english(&[word]).is_some()
        })
        .map(str::to_string)
        .collect()
}

fn is_usual(word: &str) -> bool {
    let stem = |end: &str| word.strip_suffix(end).is_some_and(|w| COMMON.contains(w));
    word.chars().all(|c| c.is_ascii_digit())
        || COMMON.contains(word)
        || ["s", "'s", "ed", "ing", "ly"].into_iter().any(stem)
}

/// The word before and the word after, as kept with a correction. A name ends
/// at the end of the sentence or at a small word.
pub fn place(before: Option<&str>, after: Option<&str>) -> String {
    let after = after.filter(|word| !JOINTS.contains(word)).unwrap_or("");
    format!("{}|{after}", before.unwrap_or(""))
}

/// Where `part` is in the text, as kept with a correction.
pub fn place_of(text: &str, part: &str) -> Option<String> {
    let all = pieces(text);
    let (at, count) = find(&all, part, 0)?;
    Some(place_at(&all, at, count))
}

fn place_at(all: &[Piece], at: usize, count: usize) -> String {
    let word = |at: usize| all.get(at).map(|piece| piece.plain.as_str());
    place(at.checked_sub(1).and_then(word), word(at + count))
}

/// The same words, from `from` on.
fn find(all: &[Piece], words: &str, from: usize) -> Option<(usize, usize)> {
    let wanted: Vec<String> = pieces(words).into_iter().map(|piece| piece.plain).collect();
    if wanted.is_empty() {
        return None;
    }
    (from..all.len())
        .find(|&at| {
            all[at..].len() >= wanted.len()
                && wanted
                    .iter()
                    .zip(&all[at..])
                    .all(|(word, piece)| *word == piece.plain)
        })
        .map(|at| (at, wanted.len()))
}

/// Put `right` in the place of `wrong`. `None`: it is not in the text.
pub fn replaced(text: &str, wrong: &str, right: &str) -> Option<String> {
    let all = pieces(text);
    let (at, count) = find(&all, wrong, 0)?;
    Some(format!(
        "{}{right}{}",
        &text[..all[at].from],
        &text[all[at + count - 1].to..]
    ))
}

/// The part of the text that sounds most like `name`, if it is near enough.
pub fn nearest(text: &str, name: &str, least: f64) -> Option<String> {
    let all = pieces(text);
    let many = pieces(name).len().max(1);
    let wanted = sound(name);
    let mut best: Option<(f64, String)> = None;
    for count in 1..=many + 2 {
        for part in all.windows(count) {
            let part = &text[part[0].from..part[count - 1].to];
            let near = similar(&sound(part), &wanted);
            if near >= least && best.as_ref().is_none_or(|(most, _)| near > *most) {
                best = Some((near, part.to_string()));
            }
        }
    }
    best.map(|(_, part)| part)
}

/// Put the user's own words where the speech model wrote something that only
/// sounds like them. `is_known` says what is right already, such as the name
/// of an app.
pub fn repair(text: &str, terms: &[Term], is_known: &dyn Fn(&str) -> bool) -> Option<Repaired> {
    let mut text = text.to_string();
    let mut used = Vec::new();
    for term in terms.iter().filter(|term| term.heard != plain(&term.right)) {
        let mut from = 0;
        loop {
            let all = pieces(&text);
            let Some((at, count)) = find(&all, &term.heard, from) else {
                break;
            };
            from = at + 1;
            // An ordinary word only changes where the user corrected it.
            let here = place_at(&all, at, count);
            if is_common(&term.heard) && !term.places.contains(&here) {
                continue;
            }
            text.replace_range(all[at].from..all[at + count - 1].to, &term.right);
            used.push(term.id);
            from = at + pieces(&term.right).len();
        }
    }
    for term in terms {
        let wanted = sound(&term.right);
        let letters = term.right.chars().filter(|c| c.is_alphabetic()).count();
        // The speech model can write ordinary words, such as Notion, by itself.
        if letters < LEAST || is_common(&term.right) {
            continue;
        }
        let many = pieces(&term.right).len();
        let all = pieces(&text);
        if find(&all, &term.right, 0).is_some() {
            // It is there already.
            continue;
        }
        let mut best: Option<(f64, usize, usize)> = None;
        for count in 1..=many + 2 {
            for at in 0..(all.len() + 1).saturating_sub(count) {
                let part = &text[all[at].from..all[at + count - 1].to];
                let near = similar(&sound(part), &wanted);
                if near < SOUNDS_LIKE || best.is_some_and(|(most, ..)| near <= most) {
                    continue;
                }
                let taken_apart = count > many && letters >= LONG && near >= SOUND_SAME_TOGETHER;
                if is_known(part) || (is_common(part) && !taken_apart) {
                    continue;
                }
                best = Some((near, at, count));
            }
        }
        if let Some((_, at, count)) = best {
            text.replace_range(all[at].from..all[at + count - 1].to, &term.right);
            used.push(term.id);
        }
    }
    used.dedup();
    (!used.is_empty()).then_some(Repaired { text, used })
}

/// What changed from one sentence to the other, without the same words at the
/// beginning and at the end: "open cloud please" and "open Claude please" are
/// "cloud" and "Claude".
pub fn difference(wrong: &str, right: &str) -> Option<(String, String)> {
    let (a, b) = (pieces(wrong), pieces(right));
    let same = |x: &Piece, y: &Piece| x.plain == y.plain;
    let start = a.iter().zip(&b).take_while(|(x, y)| same(x, y)).count();
    let most = a.len().min(b.len()) - start;
    let pairs = a.iter().rev().zip(b.iter().rev());
    let end = pairs.take(most).take_while(|(x, y)| same(x, y)).count();
    let part = |text: &str, all: &[Piece]| {
        let inner = &all[start..all.len() - end];
        let (first, last) = (inner.first()?, inner.last()?);
        Some(text[first.from..last.to].trim_matches(is_edge).to_string())
    };
    // Without any word in common they are two different sentences.
    (start + end > 0)
        .then(|| Some((part(wrong, &a)?, part(right, &b)?)))
        .flatten()
}

/// How it sounds, in few letters: "Cooper Netties" is near to "Kubernetes".
pub fn sound(text: &str) -> String {
    let mut letters: Vec<char> = text
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    let mut all = String::new();
    letters.push(' ');
    let mut at = 0;
    while at + 1 < letters.len() {
        let (this, next) = (letters[at], letters[at + 1]);
        let soft = "eiy".contains(next);
        let (written, step) = match (this, next) {
            ('p', 'h') => ("f", 2),
            ('c', 'k') => ("k", 2),
            ('c', 'h') => ("c", 2),
            ('s', 'h') => ("x", 2),
            ('t', 'h') => ("t", 2),
            ('g', 'h') => ("g", 2),
            ('w', 'h') => ("w", 2),
            ('w', 'r') => ("r", 2),
            ('k', 'n') if all.is_empty() => ("n", 2),
            ('q', 'u') => ("kw", 2),
            ('q', _) => ("k", 1),
            ('x', _) => ("ks", 1),
            ('c', _) if soft => ("s", 1),
            ('c', _) => ("k", 1),
            ('z', _) => ("s", 1),
            ('e', 'e' | 'a' | 'i') | ('i', 'e') => ("i", 2),
            ('o', 'o' | 'u') | ('e', 'w') => ("u", 2),
            ('a', 'u' | 'w') => ("o", 2),
            ('a', 'i' | 'y') | ('e', 'y') => ("e", 2),
            ('o', 'a' | 'w') => ("o", 2),
            ('y', _) => ("i", 1),
            (other, _) => {
                if !all.ends_with(other) {
                    all.push(other);
                }
                at += 1;
                continue;
            }
        };
        if !all.ends_with(written) {
            all.push_str(written);
        }
        at += step;
    }
    // The last e is silent, as in "code".
    if all.len() > 3 && all.ends_with('e') {
        all.pop();
    }
    all
}

/// From 0 to 1, for two sounds. Vowels and related sounds are often mixed up.
pub fn similar(a: &str, b: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let longer = a.len().max(b.len());
    if longer == 0 {
        return 0.0;
    }
    let vowel = |c: char| "aeiou".contains(c);
    let alone = |c: char| match c {
        'h' | 'r' | 'w' => 0.5,
        _ if vowel(c) => 0.5,
        _ => 1.0,
    };
    let swap = |x: char, y: char| {
        const NEAR: &[&str] = &[
            "bp", "dt", "gk", "vf", "sx", "cx", "cj", "jg", "mn", "vw", "lr",
        ];
        if x == y {
            0.0
        } else if vowel(x) && vowel(y) {
            0.35
        } else if NEAR.iter().any(|pair| pair.contains(x) && pair.contains(y)) {
            0.4
        } else {
            1.0
        }
    };
    let mut row: Vec<f64> = vec![0.0];
    for letter in &b {
        row.push(row[row.len() - 1] + alone(*letter));
    }
    for x in &a {
        let mut next = vec![row[0] + alone(*x)];
        for (at, y) in b.iter().enumerate() {
            let cheapest = (row[at] + swap(*x, *y))
                .min(row[at + 1] + alone(*x))
                .min(next[at] + alone(*y));
            next.push(cheapest);
        }
        row = next;
    }
    1.0 - row[b.len()] / longer as f64
}

struct Common(&'static str);

impl Common {
    fn contains(&self, word: &str) -> bool {
        use std::collections::HashSet;
        use std::sync::OnceLock;
        static ALL: OnceLock<HashSet<&'static str>> = OnceLock::new();
        ALL.get_or_init(|| self.0.split_whitespace().collect())
            .contains(word)
    }
}

/// The most usual English words, and those that people say to a computer.
static COMMON: Common = Common(
    "a able about above accept access account across act action active actually add address adult \
     after afternoon again against age ago agree ahead air album alert all allow almost alone \
     along already also always am amazing among amount an and angry animal another answer any \
     anybody anymore anyone anything anyway anywhere apart apartment app apple application apply \
     april are area aren't argue arm around arrange arrive art article as ask asleep at attach \
     attack attend audio august aunt author auto available average avoid awake away awesome awful \
     baby back bad bag bake balance ball band bank bar base basic basket bath battery be beach \
     bear beat beautiful because become bed bedroom been beer before begin beginning behind being \
     believe bell below best better between big bike bill bird birth birthday bit black blanket \
     block blood blow blue board boat body boil bold book boot border bored boring born both \
     bother bottle bottom bowl box boy brain brake bread break breakfast breathe bridge bright \
     bring broken brother brought brown browser brush build building burn bus business busy but \
     button buy by cake calendar call calm came camera camp can can't cancel candle cannot car \
     card care careful carry case cash cat catch category cause cell center central centre certain \
     chair chance change channel chapter character charge chart chat cheap check cheese chess \
     chicken child children choice choose chose church circle city clap class classic clean clear \
     clearly click climb clip clock close closed clothes cloud club coach coast coat code coffee \
     cold collect college color colour column come comfortable comma comment common company \
     compare complete computer concert condition confirm connect connection consider contact \
     contain content continue control conversation convert cook cookie cool copy corner correct \
     cost could couldn't count country couple course court cousin cover cow create credit cricket \
     cross crowd cry cup current curtain customer cut cute cycle dad daily dance danger dark dash \
     data date daughter day dead deal dear death december decide decision deep default delay \
     delete deliver delivery department depend describe description design desk desktop detail \
     device dial dictionary did didn't die diet difference different difficult dig digital dim \
     dinner direct direction dirty disable discover discuss dish display distance do doctor \
     document does doesn't dog doing dollar don't done door dot double doubt down download dozen \
     draft drag draw drawer drawing dream dress drink drive driver drop drum dry duck due during \
     dust duty each ear early earn earth easily east easy eat edge edit editor education effect \
     egg eight either electric eleven else email empty enable end energy engine english enjoy \
     enough enter entire entry equal error escape especially even evening event ever every \
     everybody everyone everything everywhere exact exactly exam example excellent except exchange \
     excited excuse exercise exit expect expensive explain explorer extra eye face fact factory \
     fail fair fall false family famous fan far farm fashion fast fat father favorite favourite \
     fear february feed feel feeling feet fell felt festival few field fight figure file fill \
     film filter final finally find fine finger finish fire first fish fit five fix flag flat \
     flight floor flow flower fly focus fold folder follow font food foot football for force \
     foreign forest forget form formal format forward found four frame free fresh friday fridge \
     friend from front fruit full fun funny further future game garden gas gate gave general get \
     gift girl give glad glass go goal god going gold gone good google got government grab grade \
     grandfather grandmother graph grass gray great green grey grocery ground group grow guess \
     guest guide guitar gym had hair half hall hand handle hang happen happy hard has hat hate \
     have haven't he head headline headphone health hear heard heart heat heavy height hello help \
     her here hers herself hey hi hide high highlight hill him himself his history hit hold hole \
     holiday home homework honest hope horse hospital hot hotel hour house how however huge human \
     hundred hungry hurry hurt husband i i'll i'm i've ice icon idea if ill image imagine \
     important in inch include increase indeed india indian information inside install instead \
     interest interesting internet into introduce invite iron is island isn't issue it item its \
     itself jacket january job join joke journey juice july jump june just keep kept key keyboard \
     kick kid kill kind king kitchen knee knew knife knock know known lady lake lamp land \
     language laptop large last late lately later latest laugh launch law lay layout lazy lead \
     leader leaf learn least leather leave left leg lemon lend length less lesson let letter \
     level library lie life lift light like likely line link lion list listen little live living \
     load local location lock log long look loose lose loss lost lot loud love lovely low lower \
     luck lucky lunch machine made magazine mail main major make man manage manager many map \
     march mark market marriage married master match mate math matter maximum may maybe me meal \
     mean meaning meant measure meat media medicine medium meet meeting member memory men mention \
     menu mess message met metal method middle midnight might mile milk million mind mine minimum \
     minute mirror miss missing mistake mix mobile mode model modern moment monday money monitor \
     month mood moon more morning most mostly mother motor mountain mouse mouth move movie much \
     multiply mum museum music must mute my myself nail name narrow nation nature near nearly \
     neck need neither nephew nervous net network never new news newspaper next nice niece night \
     nine no nobody noise none noon normal north nose not note notebook nothing notice \
     notification november now number nurse object ocean october of off offer office often oh oil \
     ok okay old on once one onion online only open operation opinion opposite option or orange \
     order ordinary organize original other ought our ours out outdoor outside oven over own owner \
     pack package page paid pain paint pair pan pants paper paragraph parent park part partner \
     party pass past paste path pause pay peace pen pencil people pepper percent perfect perhaps \
     person personal phone photo piano pick picture pie piece pillow pin pink pipe place plan \
     plane planet plant plastic plate play player please plenty plug plus pm pocket poem point \
     police polite pool poor popular position possible post pot potato pound power practice prayer \
     prefer prepare present president press pretty previous price print printer private probably \
     problem process product professor profile program progress project promise proper protect \
     proud prove provide public pull pump purple purpose push put quality quarter queen question \
     queue quick quickly quiet quit quite race radio rain raise random rate rather reach read \
     reader ready real really reason receipt receive recent recipe recommend record red reduce \
     refresh refuse regular relax release remember remind reminder remove rent repair repeat \
     replace reply report request rest restart restaurant result return review rice rich ride \
     right ring rise river road robot rock role roll roof room root rose round route row rule run \
     sad safe safety said salad salary sale salt same sand saturday save saw say scale scan scene \
     schedule school science score screen screenshot scroll sea search season seat second secret \
     section see seem select sell send sense sentence separate september series serious serve \
     service set setting settings seven several shade shake shall shape share sharp she sheet \
     shelf shell shine ship shirt shoe shoot shop shopping short should shoulder shout show \
     shower shut shy sick side sign signal silent silver similar simple since sing singer single \
     sink sister sit site six size skill skin skip skirt sky sleep slice slide slightly slow \
     slowly small smart smell smile smoke smooth snack snake snow so soap social sock soft \
     software sold soldier some somebody someone something sometimes somewhere son song soon \
     sorry sort sound soup south space speak speaker special speech speed spell spend spoon sport \
     spot spread spring square stage stair stamp stand standard star start state station stay \
     steal step stick still stone stop store storm story straight strange street strong student \
     study stuff stupid style subject submit subway succeed success such sudden suddenly sugar \
     suggest suit summary summer sun sunday sunny super support suppose sure surprise sweet swim \
     switch system tab table tablet take talk tall tap tape task taste tax taxi tea teach teacher \
     team tear technology telephone television tell temperature ten tennis term test text than \
     thank thanks that that's the theater their them theme themselves then there there's these \
     they thick thin thing think third thirsty thirty this those though thought thousand three \
     throat through throw thumb thunder thursday ticket tidy tie tiger tight till time timer tiny \
     tip tired title to today together toilet told tomato tomorrow tone tongue tonight too took \
     tool tooth top topic total touch tour towards towel tower town toy track trade traffic train \
     translate translation travel tree trick trip trouble truck true trust truth try tube tuesday \
     tune turn tv twelve twenty twice two type ugly umbrella uncle under understand undo \
     unfortunately unit university unless until up update upgrade upload upon upper upset us use \
     used useful user usual usually vacation valley value van various vegetable version very via \
     video view village violin visit voice volume wait wake walk wall want war warm warn was wash \
     wasn't waste watch water wave way we weak wear weather web website wedding wednesday week \
     weekend weekly weigh weight welcome well went were weren't west wet what what's wheel when \
     where which while whisper white who who's whole whom whose why wide wife wild will win wind \
     window windows wine winner winter wire wise wish with within without woman women won't wonder \
     wonderful wood wooden word work worker world worry worse worst worth would wouldn't wrap \
     write writer writing wrong yard yeah year yellow yes yesterday yet you you'll you're young \
     your yours yourself zero zone zoo",
);

#[cfg(test)]
mod tests {
    use super::*;

    fn term(right: &str) -> Term {
        Term {
            id: 1,
            heard: plain(right),
            right: right.into(),
            places: Vec::new(),
        }
    }

    fn corrected(heard: &str, right: &str, places: &[&str]) -> Term {
        Term {
            id: 2,
            heard: heard.into(),
            right: right.into(),
            places: places.iter().map(|place| place.to_string()).collect(),
        }
    }

    fn fix(text: &str, terms: &[Term]) -> Option<String> {
        repair(text, terms, &|_| false).map(|fixed| fixed.text)
    }

    #[test]
    fn known_words_are_found_by_their_sound() {
        let terms = ["Kubernetes", "Supabase", "Ollama", "Priyanka", "Hyderabad"].map(term);
        for (heard, right) in [
            (
                "search for cooper netties tutorials",
                "search for Kubernetes tutorials",
            ),
            ("open the cubanetes page", "open the Kubernetes page"),
            ("open super base", "open Supabase"),
            ("what is oh llama", "what is Ollama"),
            ("write a mail to Prianka", "write a mail to Priyanka"),
            ("weather in hydrabad", "weather in Hyderabad"),
        ] {
            assert_eq!(fix(heard, &terms).as_deref(), Some(right), "{heard}");
        }
    }

    #[test]
    fn ordinary_sentences_stay_as_they_are() {
        let terms = [
            "Kubernetes",
            "Supabase",
            "Ollama",
            "Priyanka",
            "Hyderabad",
            "Claude",
            "Tauri",
            "Anjali",
            "Falcon",
            "Osmania",
            "Redis",
            "Notion",
        ]
        .map(term);
        for text in [
            "open Notepad and type hello",
            "what is the weather in Delhi",
            "the cloud is dark today",
            "search for cloud storage",
            "set the volume to fifty percent",
            "write a story about a brave princess",
            "how do I cook rice without a cooker",
            "close all the windows on my desktop",
            "translate good morning to German",
            "who won the match yesterday",
            "send the file to my brother",
            "open the calculator and add ten and twenty",
            "please reduce the speaker volume",
            "make a note in my notebook",
            // It is right already.
            "open the Kubernetes page",
        ] {
            assert_eq!(fix(text, &terms), None, "{text}");
        }
    }

    #[test]
    fn a_correction_is_used_the_next_time() {
        let rare = [corrected("hookham", "Hukum", &[])];
        assert_eq!(
            fix("open the hookham folder", &rare).as_deref(),
            Some("open the Hukum folder")
        );
        // "Cloud" is a word of its own, so the place counts.
        let usual = [corrected("cloud", "Claude", &["open|"])];
        for (heard, right) in [
            ("open cloud", Some("open Claude")),
            (
                "Open cloud and type hello",
                Some("Open Claude and type hello"),
            ),
            ("search for cloud storage", None),
            ("open cloud storage", None),
            ("the cloud", None),
        ] {
            assert_eq!(fix(heard, &usual).as_deref(), right, "{heard}");
        }
    }

    #[test]
    fn the_name_of_an_app_is_no_mistake() {
        let terms = [term("Priyanka")];
        let fixed = repair("open Prianka", &terms, &|name| name == "Prianka");
        assert_eq!(fixed, None);
    }

    #[test]
    fn the_difference_between_two_sentences_is_found() {
        let pair = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        assert_eq!(
            difference("open cloud please", "open Claude please"),
            pair("cloud", "Claude")
        );
        assert_eq!(
            difference("open note bad", "Open Notepad."),
            pair("note bad", "Notepad")
        );
        assert_eq!(difference("good morning", "open Edge"), None);
        assert_eq!(difference("open Edge", "open Edge"), None);
        assert_eq!(
            difference("send it to Ravi", "send it to Ravi Kumar"),
            None,
            "nothing was wrong, something was missing"
        );
    }

    #[test]
    fn the_place_of_a_word_is_kept_without_the_rest() {
        assert_eq!(place_of("open cloud", "cloud").as_deref(), Some("open|"));
        assert_eq!(
            place_of("open cloud and mail", "cloud").as_deref(),
            Some("open|")
        );
        assert_eq!(
            place_of("the cloud storage", "cloud").as_deref(),
            Some("the|storage")
        );
        assert_eq!(place_of("open it", "cloud"), None);
    }

    #[test]
    fn words_are_replaced_and_found_by_sound() {
        assert_eq!(
            replaced("open cloud, please", "Cloud", "Claude").as_deref(),
            Some("open Claude, please")
        );
        assert_eq!(replaced("open clouds", "cloud", "Claude"), None);
        assert_eq!(
            nearest("open cloud", "Claude", 0.55).as_deref(),
            Some("cloud")
        );
        assert_eq!(
            nearest("search for cooper netties", "Kubernetes", 0.55).as_deref(),
            Some("cooper netties")
        );
        assert_eq!(nearest("open Chrome", "Edge", 0.55), None);
    }

    #[test]
    fn usual_words_are_known() {
        assert!(is_common("open the clouds"));
        assert!(is_common("working 20 hours"));
        assert!(!is_common("open Kubernetes"));
        assert!(!is_common("hookham"));
        assert!(is_usual("volumes") && !is_usual("opposition"));
    }
}
