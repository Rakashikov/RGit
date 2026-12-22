# 7. RGit updates itself, and trusts only its own signature

**Decision.** `rgit-update` reads one signed note from the newest release on GitHub. It holds the version and
the SHA-256 of the program. The key is compiled in, the signature is Ed25519 through `ring`. The new
program loads beside the running one and takes its name when RGit is closed.

**Why.** RGit is one file, so replacing it is two renames. An installer that runs in the background would
need more: a second program, its own errors, and a window that flashes. The note is signed and not only the
program, so that an old release cannot be passed off as a new one.

Nobody is asked and nobody is interrupted: a restart is offered, not demanded. Programs built from
source never update themselves.

**Cost.** The list of programs in Windows shows the version that was installed first. The files carry no
certificate Windows knows, so SmartScreen warns at the first installation.
