# 5. Services live in their own crate and keep no secrets

**Decision.** `rgit-hosting` talks to GitHub, GitLab and others with `ureq`, a small blocking client
that runs on the background executor. Sign-ins come from `git credential`. An access token
that the user gives to RGit goes to the same helper under the name `rgit`, apart from those of Git.

**Why.** An async runtime beside GPUI's own would be a second scheduler for a few requests. Git
already has a safe store on every system, and a push then uses the same account.
Its sign-in is often not enough, though: the one for GitLab opens repositories but not the API.

**Cost.** Without a credential helper there is no sign-in. Bitbucket and Azure DevOps only open their pages in
the browser so far.
