use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Service {
    GitHub,
    GitLab,
    Bitbucket,
    Azure,
    Gitea,
    /// Also Codeberg. It speaks the language of Gitea.
    Forgejo,
}

impl Service {
    pub const ALL: [Self; 6] = [
        Self::GitHub,
        Self::GitLab,
        Self::Bitbucket,
        Self::Azure,
        Self::Gitea,
        Self::Forgejo,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Bitbucket => "Bitbucket",
            Self::Azure => "Azure DevOps",
            Self::Gitea => "Gitea",
            Self::Forgejo => "Forgejo",
        }
    }

    /// What this service calls a pull request.
    pub fn request(self) -> &'static str {
        match self {
            Self::GitLab => "merge request",
            _ => "pull request",
        }
    }

    /// The server everybody means by its name. `None` when everybody runs their own.
    pub fn usual_host(self) -> Option<&'static str> {
        match self {
            Self::GitHub => Some("github.com"),
            Self::GitLab => Some("gitlab.com"),
            Self::Bitbucket => Some("bitbucket.org"),
            Self::Azure => Some("dev.azure.com"),
            Self::Gitea => Some("gitea.com"),
            Self::Forgejo => None,
        }
    }

    /// Whether [`crate::Client`] can talk to this server. Bitbucket and Azure speak another
    /// language on servers of their own; those open in the browser.
    pub fn has_api(self, host: &str) -> bool {
        match self {
            Self::Bitbucket | Self::Azure => self.usual_host() == Some(host),
            _ => true,
        }
    }

    /// The page of `host` where an access token is made, filled in where the service can do that.
    pub fn token_page(self, host: &str) -> Option<String> {
        match self {
            Self::GitHub => Some(format!(
                "https://{host}/settings/tokens/new?description=RGit&scopes=repo"
            )),
            Self::GitLab => Some(format!(
                "https://{host}/-/user_settings/personal_access_tokens?name=RGit&scopes=api"
            )),
            Self::Gitea | Self::Forgejo => {
                Some(format!("https://{host}/user/settings/applications"))
            }
            Self::Bitbucket => {
                Some("https://id.atlassian.com/manage-profile/security/api-tokens".into())
            }
            // It belongs to an organisation, which the name of the server does not tell.
            Self::Azure => None,
        }
    }

    /// Guesses by the name of the server. `None` for a server that could be anything.
    pub fn of_host(host: &str) -> Option<Self> {
        let host = host.to_ascii_lowercase();
        let has = |word: &str| host.contains(word);
        if has("github") {
            Some(Self::GitHub)
        } else if has("gitlab") {
            Some(Self::GitLab)
        } else if has("bitbucket") {
            Some(Self::Bitbucket)
        } else if has("dev.azure.com") || has("visualstudio.com") {
            Some(Self::Azure)
        } else if has("forgejo") || has("codeberg.org") {
            Some(Self::Forgejo)
        } else if has("gitea") {
            Some(Self::Gitea)
        } else {
            None
        }
    }
}

/// One repository on a service.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Project {
    pub service: Service,
    /// With the port, when it has one.
    pub host: String,
    /// `owner/name`, or longer. For Azure `organisation/project/_git/name`.
    pub path: String,
}

impl fmt::Display for Project {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.path.replace("/_git/", "/"))
    }
}

impl Project {
    /// Understands the address of a remote, over HTTPS or SSH.
    pub fn of_remote(url: &str) -> Option<Self> {
        Self::of_known_remote(url, |_| None)
    }

    /// Like [`Self::of_remote`], but asks `known` first what runs on a server.
    pub fn of_known_remote(url: &str, known: impl Fn(&str) -> Option<Service>) -> Option<Self> {
        let (host, path) = split(url)?;
        let service = known(&host).or_else(|| Service::of_host(&host))?;
        Some(Self::tidy(Self {
            service,
            host,
            path,
        }))
    }

    /// Azure has several addresses for one repository: for SSH, from its time as Visual Studio,
    /// and without the project when that has the same name.
    fn tidy(mut self) -> Self {
        if self.service != Service::Azure {
            return self;
        }
        let host = self.host.to_ascii_lowercase();
        let old = host.strip_suffix(".visualstudio.com");
        let old = old.filter(|organisation| *organisation != "vs-ssh");
        let path = match old {
            Some(organisation) => {
                let path = self.path.strip_prefix("DefaultCollection/");
                format!("{organisation}/{}", path.unwrap_or(&self.path))
            }
            None => self.path.clone(),
        };
        let parts: Vec<_> = path.split('/').collect();
        let (organisation, project, name) = match parts[..] {
            ["v3", organisation, project, name] | [organisation, project, "_git", name] => {
                (organisation, project, name)
            }
            [organisation, "_git", name] => (organisation, name, name),
            _ => return self,
        };
        self.path = format!("{organisation}/{project}/_git/{name}");
        self.host = "dev.azure.com".into();
        self
    }

    /// The organisation on Azure it belongs to.
    pub fn organisation(&self) -> Option<&str> {
        let organisation = self.path.split('/').next();
        organisation.filter(|_| self.service == Service::Azure)
    }

    pub fn page(&self) -> String {
        format!("https://{}/{}", self.host, self.path)
    }

    pub fn commit_page(&self, id: &str) -> String {
        let page = self.page();
        match self.service {
            Service::GitHub | Service::Gitea | Service::Forgejo | Service::Azure => {
                format!("{page}/commit/{id}")
            }
            Service::GitLab => format!("{page}/-/commit/{id}"),
            Service::Bitbucket => format!("{page}/commits/{id}"),
        }
    }

    pub fn branch_page(&self, branch: &str) -> String {
        let page = self.page();
        let branch = encode(branch, true);
        match self.service {
            Service::GitHub => format!("{page}/tree/{branch}"),
            Service::GitLab => format!("{page}/-/tree/{branch}"),
            Service::Bitbucket => format!("{page}/branch/{branch}"),
            Service::Azure => format!("{page}?version=GB{}", encode(&branch, false)),
            Service::Gitea | Service::Forgejo => format!("{page}/src/branch/{branch}"),
        }
    }

    /// The page with what the service has built and tested.
    pub fn runs_page(&self) -> String {
        let page = self.page();
        match self.service {
            Service::GitLab => format!("{page}/-/pipelines"),
            Service::Bitbucket => format!("{page}/pipelines"),
            // They belong to the project, not to one of its repositories.
            Service::Azure => match page.split_once("/_git/") {
                Some((project, _)) => format!("{project}/_build"),
                None => page,
            },
            Service::GitHub | Service::Gitea | Service::Forgejo => format!("{page}/actions"),
        }
    }

    /// The page where a pull request from this branch is written.
    pub fn new_request_page(&self, branch: &str) -> String {
        let page = self.page();
        let part = encode(branch, false);
        match self.service {
            Service::GitHub => format!("{page}/compare/{}?expand=1", encode(branch, true)),
            Service::GitLab => {
                format!("{page}/-/merge_requests/new?merge_request%5Bsource_branch%5D={part}")
            }
            Service::Bitbucket => format!("{page}/pull-requests/new?source={part}"),
            Service::Azure => format!("{page}/pullrequestcreate?sourceRef={part}"),
            Service::Gitea | Service::Forgejo => format!("{page}/compare/{}", encode(branch, true)),
        }
    }
}

/// The server in the address of a remote. `None` for a folder.
pub fn host_of(url: &str) -> Option<String> {
    split(url).map(|(host, _)| host)
}

/// Server and path of an address like `https://host/a/b.git` or `git@host:a/b.git`.
fn split(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (host, path) = match url.split_once("://") {
        Some(("https" | "http", rest)) => rest.split_once('/')?,
        Some(("ssh" | "git", rest)) => {
            let (host, path) = rest.split_once('/')?;
            // The port of SSH says nothing about the web page.
            (host.rsplit_once(':').map_or(host, |(host, _)| host), path)
        }
        Some(_) => return None,
        None => url.split_once(':')?,
    };
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    // One letter is a drive: `C:/projects/a` is a folder and not a server.
    let is_server = host.len() > 1
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c));
    (is_server && path.contains('/')).then(|| (host.to_owned(), path.to_owned()))
}

/// Percent-encoding for a part of an address.
pub(crate) fn encode(text: &str, keep_slashes: bool) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            b'/' if keep_slashes => "/".into(),
            byte => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a wrong address must fail the test")]
mod tests {
    use super::*;

    #[test]
    fn remotes_of_all_services_are_understood() {
        for (url, service, page) in [
            (
                "https://github.com/ada/engine.git",
                Service::GitHub,
                "https://github.com/ada/engine",
            ),
            (
                "git@gitlab.example.com:team/tools/engine.git",
                Service::GitLab,
                "https://gitlab.example.com/team/tools/engine",
            ),
            (
                "ssh://git@bitbucket.org:7999/ada/engine",
                Service::Bitbucket,
                "https://bitbucket.org/ada/engine",
            ),
            (
                "https://ada:secret@codeberg.org/ada/engine/",
                Service::Forgejo,
                "https://codeberg.org/ada/engine",
            ),
            (
                "git@ssh.dev.azure.com:v3/org/project/engine",
                Service::Azure,
                "https://dev.azure.com/org/project/_git/engine",
            ),
            (
                "https://org.visualstudio.com/DefaultCollection/project/_git/engine",
                Service::Azure,
                "https://dev.azure.com/org/project/_git/engine",
            ),
            (
                "org@vs-ssh.visualstudio.com:v3/org/project/engine",
                Service::Azure,
                "https://dev.azure.com/org/project/_git/engine",
            ),
            (
                "https://org@dev.azure.com/org/_git/engine",
                Service::Azure,
                "https://dev.azure.com/org/engine/_git/engine",
            ),
        ] {
            let project = Project::of_remote(url).unwrap();
            assert_eq!((project.service, project.page().as_str()), (service, page));
        }
    }

    #[test]
    fn folders_and_unknown_servers_have_no_page() {
        for url in [
            "C:/projects/github/engine",
            "/srv/git/github.git",
            "file:///srv/github/engine",
            "https://git.example.com/ada/engine",
            "https://github.com/ada",
        ] {
            assert_eq!(Project::of_remote(url), None, "{url}");
        }
    }

    #[test]
    fn every_service_has_a_page_with_its_runs() {
        for (url, page) in [
            (
                "https://github.com/ada/engine",
                "https://github.com/ada/engine/actions",
            ),
            (
                "https://gitlab.com/a/b/engine",
                "https://gitlab.com/a/b/engine/-/pipelines",
            ),
            (
                "https://dev.azure.com/org/proj/_git/engine",
                "https://dev.azure.com/org/proj/_build",
            ),
        ] {
            assert_eq!(Project::of_remote(url).unwrap().runs_page(), page);
        }
    }

    #[test]
    fn a_connected_server_is_known_whatever_its_name() {
        let known = |host: &str| (host == "git.example.com").then_some(Service::GitLab);
        for url in [
            "https://git.example.com/team/engine.git",
            "ssh://git@git.example.com:2222/team/engine",
        ] {
            let project = Project::of_known_remote(url, known).unwrap();
            assert_eq!(project.service, Service::GitLab);
            assert_eq!(project.page(), "https://git.example.com/team/engine");
        }
        let other = Project::of_known_remote("https://github.com/ada/engine", known).unwrap();
        assert_eq!(other.service, Service::GitHub);
    }

    #[test]
    fn names_of_branches_are_encoded() {
        let project = Project::of_remote("https://github.com/ada/engine").unwrap();
        assert_eq!(
            project.branch_page("fix/a b#1"),
            "https://github.com/ada/engine/tree/fix/a%20b%231"
        );
    }
}
