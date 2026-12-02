# Google Calendar sync

Optional. Without it the Dashboard still has its own calendar and a per-person
ICS feed (Settings > Calendar) that any calendar app can subscribe to.

## What sync does
- **Push:** studio-wide meetings, events and milestones are created and kept
  up to date in one Google calendar. Each event is tagged with the Dashboard
  entry id so it is never duplicated. Team-only, archived and cancelled entries
  are removed from Google.
- **Pull:** events created directly in that Google calendar appear in the
  Dashboard as read-only entries (marked with a sync icon). Edit them in Google.
- Runs every `GOOGLE_SYNC_MINUTES` (default 15) and on "Sync now". Uses
  Google's incremental sync tokens, so each run fetches only changes.

Use a **dedicated shared calendar** (for example "ROMA studio") rather than
someone's personal primary calendar.

## One-time setup (Google Cloud)
1. Go to https://console.cloud.google.com/ and create a project (any name).
2. **APIs & Services > Library**: enable **Google Calendar API**.
3. **APIs & Services > OAuth consent screen**: choose *Internal* if the studio
   uses Google Workspace, otherwise *External* and add the connecting
   account as a test user. Scopes needed:
   `openid`, `email`, `https://www.googleapis.com/auth/calendar.events`.
4. **APIs & Services > Credentials > Create credentials > OAuth client ID**:
   type *Web application*. Authorised redirect URI:
   `https://<your dashboard origin>/api/google/callback`
   (must match `DASHBOARD_PUBLIC_ORIGIN` exactly).
5. Copy the client ID and secret into the server's environment (never the repo):
   ```sh
   GOOGLE_CLIENT_ID=...apps.googleusercontent.com
   GOOGLE_CLIENT_SECRET=...
   DASHBOARD_SECRET_KEY=$(dashboard-server gen-key)   # once; keep it
   # optional
   GOOGLE_REDIRECT_URL=https://dashboard.example.com/api/google/callback
   GOOGLE_SYNC_MINUTES=15
   ```
6. Restart the server.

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
- Errors from Google show in Settings > Calendar and in the server log.
- An *External* app in testing mode issues refresh tokens that expire after
  7 days. Publish the consent screen (no verification is needed for an
  internal-sized user count, Google will show a warning) or use Workspace
  *Internal* to avoid reconnecting weekly.
