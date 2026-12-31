//! The AI services in Settings: keys, models, tests, consent and the order.
//! A key goes from the page to Windows Credential Manager and never back.

use std::sync::mpsc::{self, Sender};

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
    }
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
        .map_err(said)
}

/// Deletes the key and takes the consent back.
#[tauri::command(async)]
pub fn remove_service(hukum: State<Hukum>, id: Id) -> Reply<()> {
    // Even if the key stays, nothing is sent any more.
    hukum
        .change(|choices| choices.services.remove(id))
        .map_err(said)?;
    if id.takes_key() {
        keys::delete(id).map_err(said)?;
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
