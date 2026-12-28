# Security Policy
This is the fork [ephb/WinRust](https://github.com/ephb/WinRust): upstream commit `b9cbbdd7` plus security fixes, built from
source by whoever runs it. It is not affiliated with the upstream WinRust project.
## Supported versions
Only the current head of the `hardened` branch, once the fixes are merged there. They reach `hardened` through pull
requests that the owner reviews and merges. As long as `git rev-parse origin/hardened` prints
`b9cbbdd7ec39b2c726a6c318e0633c7142caa902`, that has not happened: `hardened` is then still the unpatched upstream
commit, and the code that holds the fixes, and that reports should be made against, is the head of the `integration`
branch.

The fork publishes no binaries and has no automatic updates
(see [CODE_SIGNING.md](CODE_SIGNING.md)); a fix reaches a machine when a newer commit is built and run there.
## Reporting a vulnerability
Please report security vulnerabilities in this fork privately using GitHub's **Report a vulnerability** feature:
https://github.com/ephb/WinRust/security/advisories/new
Do not report undisclosed vulnerabilities in public Issues, Discussions or pull requests.
A problem that is also present in the upstream project should be reported to that project too, through its own
security policy; this fork cannot fix upstream's releases.
Please include, when possible:
- The affected commit and Windows version.
- The security impact and conditions required to reproduce it.
- Clear reproduction steps or a minimal proof of concept.
- Any relevant logs or screenshots, with personal data and secrets removed.
This is a one-person fork: there is no response-time promise and no bug bounty. Please avoid accessing data that is not
yours, disrupting services, or testing against other people's systems.
