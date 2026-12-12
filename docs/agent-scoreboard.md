# Agent scoreboard

The **Agents** page shows how AI agents' pull requests held up across the
studio's public repositories: merged, kept, reverted or fixed later, how often
CI passed first time and what each change cost in CI minutes. AgentEvals
computes it (its `docs/scoreboard.md` defines every number and its limits);
the Dashboard stores and shows it.

```
AgentEvals daily workflow (main, schedule) ──scoreboard JSON──> POST /v1/agent-scores
   GitHub OIDC token, audience = this Dashboard          ├─ verify token (same verifier as software health)
                                                          ├─ repository == AGENT_SCORES_REPOSITORY
                                                          ├─ ref == refs/heads/main, event schedule or workflow_dispatch
                                                          ├─ token id (jti) unused, generated_at within 24 h
                                                          └─ validate + clean, store snapshot (newest 60 kept)
web app <── GET /api/agents (signed in) ── newest snapshot
```

## Set up
1. On the server: `AGENT_SCORES_REPOSITORY=ROMAGroup/AgentEvals` (and, as for
   software health, `HEALTH_GITHUB_OWNERS=ROMAGroup`). Unset, uploads get 503.
2. In AgentEvals on GitHub: repository variable `DASHBOARD_URL` = this
   Dashboard's public origin. Its `scoreboard` workflow then uploads daily;
   run it by hand from the Actions tab for the first one.

## Rules
- **Only main publishes.** A PR can change the scoring code, so tokens from
  any other ref, or from `push`/`pull_request` events, are refused.
- **One token, one upload.** A replayed token gets 409.
- **Validated and cleaned.** Fixed schema (`roma.agent-scoreboard/1`), at most
  3,000 PRs and 500 groups, rates within 0 to 1, control characters stripped,
  text cut short, PR links kept only if they point to `https://github.com/`.
- **Who sees it.** Anyone signed in. It holds only public GitHub facts (titles,
  numbers, CI results), no logins or PR text, so no team or role filter applies.
- Not part of history: snapshots are replaced, and only the newest 60 kept.

## API
| Endpoint | Returns |
|---|---|
| `POST /v1/agent-scores` | Accept a scoreboard (OIDC only, as above). 201 on success. |
| `GET /api/agents` | `{configured, received_at, source, scoreboard}`; `scoreboard` is null before the first upload. |
