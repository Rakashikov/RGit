# 5. Services live in their own crate and keep no secrets

**Decision.** `rgit-hosting` talks to GitHub, GitLab and others with `ureq`, a small blocking client
that runs on the background executor. Sign-ins come from `git credential`; RGit stores none.

**Why.** An async runtime beside GPUI's own would be a second scheduler for a few requests. Git
already has a safe store on every system, and a push then uses the same account.

**Cost.** Without a credential helper there is no sign-in. Bitbucket and Azure DevOps only open their pages in
the browser so far.
