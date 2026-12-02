# Software health

How the studio's code is doing, in one place. Every time our automatic tests run on GitHub, they send a short report here. You don't need to know how that works to read it.

## Is everything OK?

Open **Software health** in the left menu.

![All projects](../../public/guide/health-list.png)

Each project gets one word:

| Word | What it means |
|---|---|
| **Passing** | Everything that must work, works. |
| **Failing** | Something that must work is broken. |
| **Unstable** | It works, but something needs a look (a test that only passes sometimes, or something getting slower). |
| **Pending** | New changes are still being tested. |
| **Stale** | No recent results, so we can't be sure. |
| **No data** | Nothing reported yet. |

The coloured strip shows each of the last 30 days: green was fine, red had a failure, yellow had something to look at.

## What broke, and when?

Click a project. The box at the top answers in a sentence, for example "Failing since 4f2a1c9", which is the change that broke it.

![One project](../../public/guide/health-project.png)

Below that you'll see which tests fail most, tests that pass only sometimes ("flaky"), and whether things are getting slower.

## Dig into one failure

Click a check's name to see that test run: which tests failed, and the message each one gave. **Open in CI** goes to the full log on GitHub.

![One test run](../../public/guide/health-run.png)

**Verified** means the report provably came from that project's own GitHub workflow.

## Setting a project up

People who manage projects add them with **Add project**, then copy the setup snippet from the project's **Settings** into its GitHub workflow. Badges for a README are there too. The technical details are in `docs/software-health.md`.

![Project settings](../../public/guide/health-settings.png)
