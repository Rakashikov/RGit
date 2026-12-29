use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicBool},
};

use rgit_core::{Index, ObjectId, Repo};
use rgit_hosting::Client;
use serde_json::Value;

use crate::{Access, Account};

type Connect = Box<dyn Fn(&Account) -> Result<Client, String> + Send + Sync>;

/// What stays between two calls.
pub struct House {
    session: PathBuf,
    /// How the assistant calls itself.
    guest: Mutex<Option<String>>,
    /// The names in the code of one project. Reading them takes a while.
    index: Mutex<Option<(PathBuf, Arc<Index>)>>,
    connect: Connect,
}

impl House {
    pub fn new(session: PathBuf) -> Self {
        Self::with(session, Box::new(connect))
    }

    /// With another way to the services, for tests.
    pub fn with(session: PathBuf, connect: Connect) -> Self {
        Self {
            session,
            guest: Mutex::default(),
            index: Mutex::default(),
            connect,
        }
    }

    pub(crate) fn session(&self) -> &std::path::Path {
        &self.session
    }

    pub(crate) fn access(&self) -> Access {
        Access::read(&self.session)
    }

    pub(crate) fn connect(&self, account: &Account) -> Result<Client, String> {
        (self.connect)(account)
    }

    pub(crate) fn greet(&self, info: &Value) {
        if let Some(name) = name_of(info) {
            *self.guest.lock().unwrap_or_else(PoisonError::into_inner) = Some(name);
        }
    }

    /// Who is asking. It is only what the program says about itself.
    pub(crate) fn guest(&self, params: &Value) -> String {
        name_of(&params["_meta"]["io.modelcontextprotocol/clientInfo"])
            .or_else(|| {
                let guest = self.guest.lock();
                guest.unwrap_or_else(PoisonError::into_inner).clone()
            })
            .unwrap_or_else(|| "An assistant".to_owned())
    }

    pub(crate) fn index(&self, repo: &Repo, commit: ObjectId) -> Result<Arc<Index>, String> {
        let mut kept = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        let root = repo.root();
        let known = kept.as_ref().filter(|(of, _)| *of == root);
        let known = known.map(|(_, index)| index);
        let index = repo
            .index(commit, known, &AtomicBool::new(false))
            .map_err(|error| error.to_string())?
            .ok_or("The names in the code could not be read")?;
        *kept = Some((root, index.clone()));
        Ok(index)
    }
}

fn name_of(info: &Value) -> Option<String> {
    let name = info["title"].as_str().or_else(|| info["name"].as_str())?;
    // It comes to the screen of the user.
    let name: String = name
        .chars()
        .filter(|letter| letter.is_alphanumeric() || " -_.".contains(*letter))
        .take(40)
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Git keeps the sign-in. It is asked without a window, and the token never leaves this program
/// except to its own service.
fn connect(account: &Account) -> Result<Client, String> {
    let host = &account.host;
    let organisation = account.organisation.as_deref();
    let token = if account.has_token {
        rgit_core::token(host)
    } else {
        rgit_core::credential(host, organisation, false)
    };
    let token = token.map_err(|error| error.to_string())?.ok_or_else(|| {
        format!(
            "RGit is not signed in to {host} any more. The user has to connect the account again."
        )
    })?;
    Client::new(account.service, host, organisation, &token)
        .ok_or_else(|| format!("RGit cannot talk to {} yet", account.service.name()))
}
