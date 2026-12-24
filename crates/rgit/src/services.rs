//! How the services look: their names, and signs in one colour.

use gpui_kit::{Hsla, IntoElement, Pixels, SharedString, Styled as _, svg};
use rgit_hosting::Service;

use crate::session::Account;

/// What people call the service on this server.
pub fn name(service: Service, host: &str) -> &'static str {
    match service {
        Service::Gitea | Service::Forgejo if host == "codeberg.org" => "Codeberg",
        _ => service.name(),
    }
}

/// A short name for an account: the service, or its server when that is not the usual one.
pub fn label(account: &Account) -> SharedString {
    let name = name(account.service, &account.host);
    if account.service.usual_host() == Some(&account.host) || name == "Codeberg" {
        name.into()
    } else {
        account.host.clone().into()
    }
}

/// `None` is a server nobody knows anything about.
pub fn sign(
    service: Option<Service>,
    host: &str,
    size: Pixels,
    color: Hsla,
) -> impl IntoElement + use<> {
    macro_rules! file {
        ($name:literal) => {
            include_bytes!(concat!("../assets/services/", $name, ".svg")).as_slice()
        };
    }
    let picture = match service {
        Some(Service::Gitea | Service::Forgejo) if host == "codeberg.org" => file!("codeberg"),
        Some(Service::GitHub) => file!("github"),
        Some(Service::GitLab) => file!("gitlab"),
        Some(Service::Bitbucket) => file!("bitbucket"),
        Some(Service::Azure) => file!("azure"),
        Some(Service::Gitea) => file!("gitea"),
        Some(Service::Forgejo) => file!("forgejo"),
        None => file!("server"),
    };
    svg().data(picture).flex_none().size(size).text_color(color)
}
