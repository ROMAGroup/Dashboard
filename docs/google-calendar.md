# Google Calendar sync

Optional. Without it the Dashboard still has its own calendar and a per-person
ICS feed (Settings > Calendar) that any calendar app can subscribe to.

## What sync does
- **Push:** studio-wide meetings, events and milestones are created and kept
  up to date in one Google calendar. Each event is tagged with the Dashboard
  entry id. Team-only, archived, cancelled and permanently deleted entries are
  removed from Google.
- **Pull:** events created directly in that Google calendar appear in the
  Dashboard as read-only entries (marked with a sync icon). Edit them in Google.
- Runs every `GOOGLE_SYNC_MINUTES` (default 15) and on "Sync now". Uses
  Google's incremental sync tokens, so each run fetches only changes.

Use a **dedicated shared calendar** (for example "ROMA studio") rather than
someone's personal primary calendar.

## One-time setup (Google Cloud)
This works with an ordinary Google account (Gmail); no Google Workspace
needed. Use the account that owns the studio calendar.

1. Go to https://console.cloud.google.com/ and create a project (any name,
   e.g. "ROMA Dashboard").
2. **APIs & Services > Library**: enable **Google Calendar API**.
3. **APIs & Services > OAuth consent screen** (called "Google Auth Platform"
   in newer consoles):
   - User type **External**. App name "ROMA Dashboard", your email as support
     and developer contact.
   - Scopes: `openid`, `email`, `https://www.googleapis.com/auth/calendar.events`.
   - Under **Audience**, click **Publish app** so it is "In production".
     Leave it unverified; you don't need Google's review for a handful of
     users. (In "Testing" mode Google expires the connection every 7 days.)
4. **APIs & Services > Credentials > Create credentials > OAuth client ID**:
   type *Web application*. Authorised redirect URI:
   `https://<your dashboard address>/api/google/callback`
   (must match `DASHBOARD_PUBLIC_ORIGIN` exactly).
5. Put the client ID and secret in `dashboard.env` (never in the repo):
   ```sh
   GOOGLE_CLIENT_ID=...apps.googleusercontent.com
   GOOGLE_CLIENT_SECRET=...
   DASHBOARD_SECRET_KEY=...   # from: dashboard-server gen-key (once; keep it)
   ```
6. Restart the app.

When you connect, Google shows "Google hasn't verified this app". That is
expected for your own unpublished-for-review app: click **Advanced > Go to ROMA
Dashboard (unsafe)** and approve. Only the admin who connects sees this.

## Connecting (in the app)
1. Sign in as an admin and open **Settings > Calendar**.
2. Click **Connect Google Calendar** and approve with the Google account that
   owns or can edit the studio calendar.
3. Set the **calendar ID**: `primary`, or the shared calendar's ID from its
   settings in Google Calendar ("Integrate calendar" section).
4. Click **Sync now** and check the status line.

## Notes
- The refresh token is stored encrypted with `DASHBOARD_SECRET_KEY`. If the key
  changes or is lost, disconnect and connect again.
- Changing the calendar ID resets the sync state; the next run is a full sync.
- After a disconnect, connecting the same calendar again carries on where it
  was, and nothing is created twice. A shared calendar's ID is kept, also when
  another account connects. Another account's own `primary` calendar starts
  from nothing.
- While the account can't see the calendar, the sync stops and nothing is given
  up: once it is back, each event is changed in place. Choosing another calendar
  or signing in again ends the wait that failures built up.
- Errors from Google show in Settings > Calendar and in the server log.
- Each entry is sent on its own. One that Google refuses is tried again after
  about 1, 2, 4... minutes (at most 6 hours, and with some chance in it). After
  3 answers that the event itself is wrong it is parked; editing it starts
  afresh. An event that has to leave Google is tried for as long as it takes.
  When Google can't be reached, refuses the sign-in, says a limit is used up or
  allows only reading, the whole sync waits in the same way and goes on by
  itself.
- The app chooses each event's id and writes it down before sending, so an
  event is never made twice, even if the app stops in the middle.
