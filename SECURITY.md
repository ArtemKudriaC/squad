# Security policy

## Supported versions

Only the latest commit on `main` gets security fixes. squad has no published release yet.

## Report a vulnerability

Do not open a public issue for a security problem. Use GitHub's private reporting instead: open the repository's
**Security** tab, then **Report a vulnerability**. Say what is affected, how to reproduce it, and what an attacker
can do with it.

The maintainers answer within 7 days. When a fix is ready, the advisory is published with credit to you, if you want it.

## What squad runs

squad starts commands on your machine: the worker (by default the `claude` CLI), your test command, `git`, and
`gh` or `glab`. It runs them with your user's rights, in a git worktree of your repo. Treat a card like code you
run: read a card from someone else before you run it.
