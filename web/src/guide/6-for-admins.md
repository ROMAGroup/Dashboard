# For admins

Only for people who run the Dashboard. Most people never need this.

## Inviting people

**Settings > People > Invite** makes a link that lets one person join. It works once and expires after 7 days. If someone forgets their password, make them a reset link from the same page. Both links also stop working if the person who made them is deactivated or can't manage people any more. Deactivating someone ends their reset link for good, so make a new one after you reactivate them.

![People](../../public/guide/settings-people.png)

## Roles: who can do what

A role is a set of things someone is allowed to do. **Admin**, **Member** and **Viewer** come built in. Add your own (for example *Lead* or *Contractor*) and tick what each may do.

![Roles](../../public/guide/settings-roles.png)

You can only give permissions your own role has, and only change, give or take away roles whose permissions yours has too. Anything you can do because of a position you hold is yours to use, not to pass on: it ends with your term.

## Positions and appointments

A position is a seat someone holds for a while, like *Art director* or *Board member*. People who can manage positions add them under **Governance > New position**: give it a name, how many people can hold it at once, how long a term lasts (or no end), and what holders may do on top of their role.

People who can appoint pick **Appoint someone** on a position, and **End term** to take someone out, with a reason that stays in the record. A term with a set length ends by itself. Terms are never deleted, and deactivating an account ends that person's terms.

You can only make or fill a position that gives permissions your own role has, and you only see **Edit** on those. If you have a permission only because of a seat you hold, you can use it, but you can't give it to someone else or make your own seat last longer. You can still end a term in such a position, or archive it. A position nobody holds can be archived; its history stays.

The same goes for seats on a body, because its members can vote each other into its other seats. Unless your role has every permission a body's seats give, you can't put someone on it, take someone off it (by ending their term, moving their seat or deactivating their account), or change how it votes. You also can't choose the studio lead, whose vote breaks ties on every body they sit on, or move that seat to another body. You can always step down yourself.

You can't make a password reset link for someone whose role or seats can do more than your role, or who sits on such a body. If they're given a seat like that after you made the link, the link stops working; ask an admin for a new one.

Admins have every permission through their role, and there is always at least one active admin, so there is always someone who can hand powers on.

## Bodies

A body is a board, council or committee whose members vote. Make one under **Governance > New body** and set its rule: how many members must vote, the share of yes votes needed (50 means more yes than no), and how many days voting stays open. Then, when making or editing a position, choose the body under **Seat on a body**; whoever holds that position is a member. Use **Sits under** to place a body under another, such as an Art council under the Board, and **Yes needed for regulations** to set its own process for regulations (67 is two thirds). A body can't sit under itself or a body below it.

Appoint the body's first members directly. Once it opens its first motion, its seats change only by motion, though anyone can still step down. The same goes for what it sits under, and for what the bodies above it sit under: a higher body can change its regulations, so nobody is put above it, or taken away, without a vote. Fill the highest bodies first: until a body has voted, whoever you appoint to it directly also gets a say over the bodies under it.

To move a body that has voted, pick **Propose a motion** and **Move a body**. A body can move itself or one under it, but not out from under a body above it; that takes a motion of the higher body. It needs as many yes votes as changing one of the body's regulations, or as its other motions if that is more. While that vote is open, nobody can move the place it leads to directly either; that place can still move by a vote of its own. Changing a body's rule affects motions opened afterwards, not ones already open. People with **Propose in any body** can propose motions in a body they don't sit on, but only members vote.

## Teams

**Teams** in the left menu lists every team. A team has members, a lead, and the tags it follows. Anything assigned to the team or tagged with a followed tag shows on the team's page.

![Teams](../../public/guide/teams.png)

## Info types

**Settings > Info types** decides what details an **Info** item has, for example a "Tool" type with fields for licence, cost and owner.

## Agent scores

The **Agents** page fills in once two settings are made: the server's `AGENT_SCORES_REPOSITORY` names the AgentEvals repository, and AgentEvals' `DASHBOARD_URL` setting on GitHub names this Dashboard. After that, AgentEvals sends new scores every day. Only its daily run on its main branch can send them, so a pull request can't change the scores. Details: `docs/agent-scoreboard.md`.

## Google Calendar and exports

- **Settings > Calendar** connects the studio's Google Calendar so meetings and events sync both ways (`docs/google-calendar.md` has the setup). If Google doesn't take an entry, the others still go: it shows there under **Not in Google yet** with Google's reason, and is tried again by itself, less and less often. When it says it stopped trying, fix the entry, or press **Try these again**.
- **History** can show **Sign-ins and exports** to people who manage people: who signed in, wrong passwords, who downloaded everything, and calendar links made or ended. Pick a person beside it to see theirs, with the wrong passwords others gave for their account. If the app was put back to a backup, its ordinary list shows when.
- **Settings > Server** shows how the server is doing since it last started: how much it answered, refused and got wrong, and how long people waited to save. Numbers that keep growing under "too busy" or "went wrong" are worth telling whoever runs it.
- **Settings > Data > Download export** saves what people entered as one file, to read or use elsewhere. The app can't load it back: real backups are made on the computer that runs it.
