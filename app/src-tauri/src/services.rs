//! The AI services in Settings: keys, models, tests, consent and the order.
//! A key goes from the page to Windows Credential Manager and never back.

use std::sync::mpsc::{self, Sender};

use hukum_core::apps;
use hukum_core::brain::accounts::{Book, Health, MAIN, check_name, new_account};
use hukum_core::brain::services::{ALL, Checked, Id, Services, consent};
use hukum_core::keys::{self, Key};
use hukum_core::types::{Error, Result};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::worker::Job;
use crate::{Hukum, Reply, lock, pages, said};

#[derive(Serialize)]
pub struct Row {
    id: Id,
    name: &'static str,
    company: &'static str,
    /// What the company says about the data.
    data: &'static str,
    key_page: &'static str,
    needs_key: bool,
    takes_key: bool,
    has_key: bool,
    model: String,
    usual_model: &'static str,
    /// Empty: the user has to give it.
    base: String,
    local: bool,
    agreed: bool,
    /// Empty if nothing leaves this PC.
    consent: String,
    checked: Option<Checked>,
    /// Only for H Company, and only with a first key.
    keys: Vec<KeyRow>,
}

/// One of several keys. Never the key itself.
#[derive(Serialize)]
pub struct KeyRow {
    number: u32,
    name: String,
    health: Health,
}

#[derive(Serialize)]
pub struct List {
    private: bool,
    cloud_first: bool,
    first: Option<Id>,
    then: Option<Id>,
    services: Vec<Row>,
}

fn row(all: &Services, id: Id) -> Row {
    let about = id.about();
    let base = all.base(id);
    let local = all.is_local(id);
    Row {
        id,
        name: about.name,
        company: about.company,
        data: about.data,
        key_page: about.key_page,
        needs_key: id.needs_key(),
        takes_key: id.takes_key(),
        has_key: id.takes_key() && matches!(keys::load(id), Ok(Some(_))),
        model: all.model(id).into(),
        usual_model: about.model,
        base: base.into(),
        local,
        agreed: local || all.agreed(id),
        consent: if local || base.is_empty() {
            String::new()
        } else {
            consent(id, base)
        },
        checked: all.checked(id),
        keys: if id == Id::Holo {
            key_rows(all)
        } else {
            Vec::new()
        },
    }
}

fn key_rows(all: &Services) -> Vec<KeyRow> {
    if !matches!(keys::load(Id::Holo), Ok(Some(_))) {
        return Vec::new();
    }
    let book = Book::shared();
    let more = all.accounts.iter().map(|a| (a.id, a.name.as_str()));
    std::iter::once((MAIN, all.first_key_name()))
        .chain(more)
        .map(|(number, name)| KeyRow {
            number,
            name: name.into(),
            health: book.health(number),
        })
        .collect()
}

#[tauri::command(async)]
pub fn services(hukum: State<Hukum>) -> List {
    let choices = lock(&hukum.choices).clone();
    let all = &choices.services;
    List {
        private: choices.private_mode,
        cloud_first: choices.cloud_first,
        first: all.first,
        then: all.then,
        services: ALL.iter().map(|about| row(all, about.id)).collect(),
    }
}

/// In the browser. The page only names the service, never an address.
#[tauri::command]
pub fn open_key_page(id: Id) -> Reply<()> {
    let link = id.key_link().ok_or("This service needs no key.")?;
    apps::launch_url(&link).map_err(said)
}

/// Returns true if the old key was deleted, because it was for another address.
#[tauri::command(async)]
pub fn set_service(hukum: State<Hukum>, id: Id, model: String, base: String) -> Reply<bool> {
    let mut all = lock(&hukum.choices).services.clone();
    let moved = all.set(id, &model, &base).map_err(said)?;
    // First the key, so that it can never be sent to the new address.
    let deleted = moved && id.takes_key() && keys::delete(id).map_err(said)?;
    hukum
        .change(|choices| {
            let _ = choices.services.set(id, &model, &base);
        })
        .map_err(said)?;
    Ok(deleted)
}

#[tauri::command(async)]
pub fn save_key(id: Id, key: String) -> Reply<()> {
    if !id.takes_key() {
        return Err("This service needs no key.".into());
    }
    Key::new(&key)
        .and_then(|key| keys::save(id, &key))
        .map_err(said)?;
    if id == Id::Holo {
        Book::shared().forgive(MAIN);
    }
    Ok(())
}

/// A key for H Company, the first one or one more. Returns its number.
#[tauri::command(async)]
pub fn add_key(hukum: State<Hukum>, name: String, key: String) -> Reply<u32> {
    let key = Key::new(&key).map_err(said)?;
    let all = lock(&hukum.choices).services.clone();
    let Some(first) = keys::load(Id::Holo).map_err(said)? else {
        let name = check_name(&name).map_err(said)?;
        if all.accounts.iter().any(|a| a.name == name) {
            return Err("There is a key with this name already.".into());
        }
        Book::shared().remove(MAIN);
        keys::save(Id::Holo, &key).map_err(said)?;
        hukum
            .change(|choices| choices.services.key_name = name.into())
            .map_err(said)?;
        return Ok(MAIN);
    };
    let known = all.accounts.clone();
    let account = new_account(all.first_key_name(), &known, &name).map_err(said)?;
    let more = known.iter().filter_map(|a| keys::load_extra(a.id).ok()?);
    if std::iter::once(first).chain(more).any(|k| k.is_same(&key)) {
        return Err("This key is saved already.".into());
    }
    let number = account.id;
    Book::shared().remove(number);
    keys::save_extra(number, &key).map_err(said)?;
    hukum
        .change(|choices| choices.services.accounts.push(account))
        .map_err(|error| {
            let _ = keys::delete_extra(number);
            said(error)
        })?;
    Ok(number)
}

#[tauri::command(async)]
pub fn remove_key(hukum: State<Hukum>, number: u32) -> Reply<()> {
    if number == MAIN {
        return remove_first_key(&hukum);
    }
    // Even if the key stays, it is not used any more.
    hukum
        .change(|choices| choices.services.accounts.retain(|a| a.id != number))
        .map_err(said)?;
    keys::delete_extra(number).map_err(said)?;
    Book::shared().remove(number);
    Ok(())
}

/// The next key takes its place, because there is always a first one.
fn remove_first_key(hukum: &Hukum) -> Reply<()> {
    let known = lock(&hukum.choices).services.accounts.clone();
    for next in known {
        let Some(key) = keys::load_extra(next.id).map_err(said)? else {
            continue;
        };
        keys::save(Id::Holo, &key).map_err(said)?;
        Book::shared().replace(MAIN, next.id);
        hukum
            .change(|choices| {
                let all = &mut choices.services;
                all.accounts.retain(|a| a.id != next.id);
                all.key_name = next.name.clone();
            })
            .map_err(said)?;
        keys::delete_extra(next.id).map_err(said)?;
        return Ok(());
    }
    keys::delete(Id::Holo).map_err(said)?;
    Book::shared().remove(MAIN);
    hukum
        .change(|choices| choices.services.key_name.clear())
        .map_err(said)
}

#[tauri::command(async)]
pub fn test_key(hukum: State<Hukum>, number: u32) -> Reply<()> {
    wait_for(&hukum, |tx| Job::TestKey(number, tx))
}

/// Deletes the key and takes the consent back.
#[tauri::command(async)]
pub fn remove_service(hukum: State<Hukum>, id: Id) -> Reply<()> {
    let more = lock(&hukum.choices).services.accounts.clone();
    // Even if the key stays, nothing is sent any more.
    hukum
        .change(|choices| choices.services.remove(id))
        .map_err(said)?;
    if id.takes_key() {
        keys::delete(id).map_err(said)?;
    }
    if id == Id::Holo {
        for account in &more {
            keys::delete_extra(account.id).map_err(said)?;
            Book::shared().remove(account.id);
        }
        Book::shared().remove(MAIN);
    }
    Ok(())
}

/// The worker does it, so it never runs next to a task.
fn wait_for<T>(hukum: &Hukum, job: impl FnOnce(Sender<Result<T>>) -> Job) -> Reply<T> {
    let (tx, rx) = mpsc::channel();
    hukum.start(job(tx))?;
    rx.recv()
        .unwrap_or_else(|_| Err(Error::failed("this did not finish. Try again.")))
        .map_err(said)
}

#[tauri::command(async)]
pub fn test_service(hukum: State<Hukum>, id: Id) -> Reply<Checked> {
    let before = {
        let choices = lock(&hukum.choices);
        let all = &choices.services;
        (all.model(id).to_string(), all.base(id).to_string())
    };
    let able = wait_for(&hukum, |tx| Job::Test(id, tx))?;
    let mut same = true;
    hukum
        .change(|choices| {
            let all = &mut choices.services;
            // The user may have chosen another model meanwhile.
            same = (all.model(id), all.base(id)) == (before.0.as_str(), before.1.as_str());
            if same {
                all.setups.entry(id).or_default().checked = Some(able);
            }
        })
        .map_err(said)?;
    if same {
        Ok(able)
    } else {
        Err("The model was changed during the test. Test it again.".into())
    }
}

#[tauri::command(async)]
pub fn list_models(hukum: State<Hukum>, id: Id) -> Reply<Vec<String>> {
    wait_for(&hukum, |tx| Job::Models(id, tx))
}

#[tauri::command]
pub fn choose_services(hukum: State<Hukum>, first: Option<Id>, then: Option<Id>) -> Reply<()> {
    let mut all = lock(&hukum.choices).services.clone();
    all.choose(first, then).map_err(said)?;
    hukum.change(|choices| choices.services = all).map_err(said)
}

/// The user read the text for this service and agreed. The button says that
/// this also turns Private Mode off.
#[tauri::command]
pub fn give_consent(app: AppHandle, hukum: State<Hukum>, id: Id) -> Reply<()> {
    hukum
        .change(|choices| {
            choices.services.agree(id);
            choices.private_mode = false;
        })
        .map_err(said)?;
    pages::private_changed(&app, &hukum);
    Ok(())
}
