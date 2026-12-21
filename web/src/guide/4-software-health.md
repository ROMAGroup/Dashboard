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

## How SourceControl is doing

SourceControl is the studio's own version control. Its project in **Software health** has a **SourceControl** tab that looks at it three ways: the product as a whole, every copy people and agents work in (an *instance*), and the servers that hold the shared repositories.

![SourceControl overview](../../public/guide/sourcecontrol.png)

At the top you'll see how the product is doing: whether its tests pass, how many copies and servers have reported, and how many run the newest version. Below that, each copy and server gets one word:

| Word | What it means |
|---|---|
| **Healthy** | Nothing to fix. |
| **Needs attention** | Worth a look soon, for example an old version, a merge left half done, or a disk filling up. |
| **Problem** | Fix it now: damaged history, a secret in a public file, or a nearly full disk. |
| **Not heard from** | It hasn't reported for a while, so we can't be sure. |

**Most common problems** shows what goes wrong most often across everyone, and the version and operating system tables show what people run.

Click a copy or a server to see why it got its word, its repositories, its free disk space and its recent history.

![One SourceControl copy](../../public/guide/sourcecontrol-node.png)

Copies and servers report on their own once someone sets them up; the steps are in `docs/sourcecontrol.md`. Reports hold only counts and check results, never file names, paths or the work itself.

## How the AI agents are doing

**Agents** in the left menu shows how pull requests made by AI agents held up. A pull request *held up* if it went in with passing checks and nobody had to undo it or fix it with a later one. The top table compares each agent and model: how many of their changes went in, how many held up, how many were undone ("Reverted") or needed a fix ("Fixed later"), how often the checks passed the first time, and how much check time each change cost.

![Agents](../../public/guide/agents.png)

Below it is every pull request, newest first. **Didn't hold up** shows only the ones that went wrong; click a title to open it on GitHub. A change only counts as *settled* after two weeks, since problems can still turn up before then. When an agent has fewer than ten changes, its numbers say "Too few to rank": wait for more before drawing conclusions.

The scores come from AgentEvals once a day. They don't include what an agent cost in tokens or money, because agents don't record that yet.

