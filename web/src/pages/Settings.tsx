import { useEffect, useState, type FormEvent } from "react";
import { Link, NavLink, Navigate, Route, Routes, useSearchParams } from "react-router-dom";
import { Copy, Download, EllipsisVertical, KeyRound, Link2, Plus, RefreshCw, Trash2, UserPlus } from "lucide-react";
import { api, clearCache, useMutation, useQuery } from "../api";
import { useApp } from "../context";
import { timeAgo } from "../lib/dates";
import { canPassOn, membershipsPassable, seatsPassable } from "../lib/grants";
import { readTheme, saveTheme, type ThemePref } from "../lib/theme";
import { isStandalone, platform, useInstallPrompt } from "../lib/pwa";
import type { DbLane, FieldDef, FieldType, GoogleStatus, InfoType, Me, Permission, PermissionDef, PositionDef, RoleDef, ServerCounts, User } from "../types";
import { Segmented } from "../components/inputs";
import { PageHeader, Section } from "../components/Page";
import { PermissionPicker } from "../components/PermissionPicker";
import { Avatar, Badge, Button, ConfirmButton, ErrorNote, Field, IconButton, Skeleton, toast } from "../components/ui";

export function Settings() {
  const { can } = useApp();
  const people = can("people.manage");
  const infoTypes = can("info_types.manage");
  const data = can("data.export");
  const server = can("server.status");
  return (
    <div className="page settings">
      <PageHeader title="Settings" />
      <div className="settings-layout">
        <nav className="settings-nav" aria-label="Settings">
          <NavLink end to="/settings">Your account</NavLink>
          <NavLink to="/settings/integrations">Calendar</NavLink>
          {people && <NavLink to="/settings/people">People</NavLink>}
          {people && <NavLink to="/settings/roles">Roles</NavLink>}
          {infoTypes && <NavLink to="/settings/info-types">Info types</NavLink>}
          {data && <NavLink to="/settings/data">Data</NavLink>}
          {server && <NavLink to="/settings/server">Server</NavLink>}
        </nav>
        <div className="settings-body">
          <Routes>
            <Route index element={<Account />} />
            <Route path="integrations" element={<Integrations />} />
            {people && <Route path="people" element={<People />} />}
            {people && <Route path="roles" element={<Roles />} />}
            {infoTypes && <Route path="info-types" element={<InfoTypes />} />}
            {data && <Route path="data" element={<DataSettings />} />}
            {server && <Route path="server" element={<ServerStatus />} />}
            <Route path="*" element={<Navigate to="/settings" replace />} />
          </Routes>
        </div>
      </div>
    </div>
  );
}

/** How to put the Dashboard on a home screen or in an app window. */
export function InstallApp() {
  const { available, install } = useInstallPrompt();
  const installed = isStandalone();
  const where = platform();
  return (
    <Section title="Install the app">
      {installed ? (
        <p className="muted">You're using the installed app. It updates itself whenever the Dashboard does.</p>
      ) : (
        <div className="stack install-app">
          <p className="muted">
            Put the Dashboard on your home screen or dock so it opens in its own window, like any other app. No app store needed, and it updates
            itself.
          </p>
          {available && (
            <div>
              <Button icon={Download} onClick={() => install().then((ok) => ok && toast("Installed"))}>
                Install the app
              </Button>
            </div>
          )}
          {where === "ios" && (
            <ol className="install-steps">
              <li>Open this page in <strong>Safari</strong>.</li>
              <li>
                Tap the <strong>Share</strong> button (the square with an arrow).
              </li>
              <li>
                Choose <strong>Add to Home Screen</strong>, then <strong>Add</strong>.
              </li>
              <li>Open the Dashboard from your home screen and sign in once.</li>
            </ol>
          )}
          {where === "android" && !available && (
            <ol className="install-steps">
              <li>Open this page in <strong>Chrome</strong>.</li>
              <li>
                Tap the <strong>menu</strong> button (<EllipsisVertical size={15} aria-label="three dots" className="inline-icon" />), then <strong>Add to Home screen</strong> or <strong>Install app</strong>.
              </li>
            </ol>
          )}
          {where === "desktop" && !available && (
            <p className="muted">
              In Chrome or Edge, use the install button at the right end of the address bar. On an iPhone, open
              this page in Safari to see how.
            </p>
          )}
        </div>
      )}
    </Section>
  );
}

async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    toast("Copied");
  } catch {
    toast("Couldn't copy. Select the text and copy it yourself.", "bad");
  }
}

/** The version the profile form may save over: a new role is no clash with it. */
export function profileVersion(opened: Me, now: Me): number {
  return opened.name === now.name && opened.title === now.title ? now.version : opened.version;
}

function Account() {
  const { me } = useApp();
  const [opened, setOpened] = useState(me);
  // After a save, compare with what the server made of it.
  useEffect(() => {
    if (me.version === opened.version) setOpened(me);
  }, [me, opened.version]);
  const [name, setName] = useState(me.name);
  const [title, setTitle] = useState(me.title);
  const [theme, setTheme] = useState<ThemePref>(readTheme);
  const profile = useMutation();
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const pw = useMutation();
  const everywhere = useMutation();

  return (
    <>
      <Section title="Profile">
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            const mine = { name: name.trim(), title: title.trim() };
            profile.run(() => api.put<{ version: number }>("/me", { ...mine, expected_version: profileVersion(opened, me) })).then((r) => {
              if (!r) return;
              toast("Profile saved");
              setOpened({ ...me, ...mine, version: r.version });
            });
          }}
        >
          <div className="row-2">
            <Field label="Name">{(id) => <input id={id} required value={name} onChange={(e) => setName(e.target.value)} />}</Field>
            <Field label="What you do" hint="Shown next to your name, e.g. Character artist.">
              {(id) => <input id={id} maxLength={80} value={title} onChange={(e) => setTitle(e.target.value)} />}
            </Field>
          </div>
          <Field label="Email" hint="Ask an admin to change it.">{(id) => <input id={id} value={me.email} readOnly />}</Field>
          {me.positions.length > 0 && (
            <p className="muted">
              You hold {me.positions.map((p) => p.name).join(", ")}. See <Link to="/governance">Governance</Link>.
            </p>
          )}
          <ErrorNote>{profile.error}</ErrorNote>
          <div>
            <Button type="submit" busy={profile.busy}>
              Save profile
            </Button>
          </div>
        </form>
      </Section>
      <Section title="Appearance">
        <Segmented
          label="Theme"
          value={theme}
          onChange={(t) => {
            setTheme(t);
            saveTheme(t);
          }}
          options={[
            { value: "system", label: "Match system" },
            { value: "light", label: "Light" },
            { value: "dark", label: "Dark" },
          ]}
        />
      </Section>
      <InstallApp />
      <Section title="Password">
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            pw.run(() => api.post("/me/password", { current, new: next })).then((r) => {
              if (r) {
                setCurrent("");
                setNext("");
                toast("Password changed. Other devices were signed out.");
              }
            });
          }}
        >
          <div className="row-2">
            <Field label="Current password">{(id) => <input id={id} type="password" autoComplete="current-password" required value={current} onChange={(e) => setCurrent(e.target.value)} />}</Field>
            <Field label="New password" hint="At least 12 characters.">
              {(id) => <input id={id} type="password" autoComplete="new-password" minLength={12} required value={next} onChange={(e) => setNext(e.target.value)} />}
            </Field>
          </div>
          <ErrorNote>{pw.error}</ErrorNote>
          <div>
            <Button type="submit" icon={KeyRound} busy={pw.busy}>
              Change password
            </Button>
          </div>
        </form>
      </Section>
      <Section title="Sessions">
        <p className="muted">Lost a laptop, or signed in somewhere you shouldn't have? This signs you out on every device, including this one.</p>
        <ConfirmButton
          label="Sign out everywhere"
          variant="secondary"
          confirm="Sign out on every device?"
          busy={everywhere.busy}
          onConfirm={() => everywhere.run(() => api.post("/me/sign-out-everywhere")).then(() => clearCache())}
        />
      </Section>
    </>
  );
}

function Integrations() {
  const { can, meta } = useApp();
  const feed = useQuery<{ enabled: boolean }>("/me/calendar-feed");
  const [feedUrl, setFeedUrl] = useState<string | null>(null);
  const feedMut = useMutation();
  const google = useQuery<GoogleStatus>("/google");
  const g = google.data;
  const gm = useMutation();
  const [params] = useSearchParams();
  const [calId, setCalId] = useState("");
  useEffect(() => setCalId(g?.calendar_id ?? "primary"), [g?.calendar_id]);
  useEffect(() => {
    if (params.get("google") === "connected") toast("Google Calendar connected");
  }, [params]);
  const googleError = params.get("google_error");

  return (
    <>
      <Section title="Subscribe in your calendar app">
        <p className="muted">
          A private link that shows the studio's meetings, events, milestones and goal deadlines in Apple Calendar, Google Calendar, Outlook or anything that reads iCal. It shows exactly what you can see here. Treat it like a password.
        </p>
        {feedUrl ? (
          <div className="copy-row">
            <input readOnly value={feedUrl} aria-label="Calendar feed link" onFocus={(e) => e.target.select()} />
            <Button icon={Copy} onClick={() => copy(feedUrl)}>
              Copy
            </Button>
          </div>
        ) : feed.data?.enabled ? (
          <p className="form-note">You have a feed link. For safety it's only shown once; make a new one if you lost it.</p>
        ) : null}
        <div className="form-actions">
          <Button icon={Link2} busy={feedMut.busy} onClick={() => feedMut.run(() => api.post<{ url: string }>("/me/calendar-feed")).then((r) => r && setFeedUrl(r.url))}>
            {feed.data?.enabled ? "Make a new link" : "Create my feed link"}
          </Button>
          {feed.data?.enabled && (
            <ConfirmButton
              label="Turn off"
              confirm="Stop the feed? Calendar apps using it will stop updating."
              onConfirm={() => feedMut.run(() => api.del("/me/calendar-feed")).then(() => setFeedUrl(null))}
            />
          )}
        </div>
        {feed.data?.enabled && feedUrl === null && <p className="hint">Making a new link stops the old one working.</p>}
      </Section>

      <Section title="Google Calendar sync">
        {!meta.google_configured ? (
          <p className="muted">
            Not set up on this server. Whoever runs the server adds Google OAuth credentials as environment variables; the steps are in <code>docs/google-calendar.md</code> in the Dashboard repo.
          </p>
        ) : !g ? null : !g.connected ? (
          <>
            <p className="muted">
              Connect one Google calendar to the studio. Meetings, events and milestones everyone can see are copied to it, and events added in Google show up here. Team-only entries never leave the dashboard.
            </p>
            {googleError && <ErrorNote>{googleError}</ErrorNote>}
            {can("integrations.manage") ? (
              <Button variant="primary" busy={gm.busy} onClick={() => gm.run(() => api.post<{ url: string }>("/google/connect")).then((r) => r && window.location.assign(r.url))}>
                Connect Google Calendar
              </Button>
            ) : (
              <p className="form-note">An admin can connect it.</p>
            )}
          </>
        ) : (
          <div className="stack">
            <dl className="info-dl">
              {g.account_email && (
                <div>
                  <dt>Account</dt>
                  <dd>{g.account_email}</dd>
                </div>
              )}
              <div>
                <dt>Calendar</dt>
                <dd>{g.calendar_id}</dd>
              </div>
              <div>
                <dt>Last sync</dt>
                <dd>{g.last_sync_at ? timeAgo(g.last_sync_at) : "Not yet"}</dd>
              </div>
            </dl>
            {g.last_error && <ErrorNote>Last sync failed: {g.last_error}</ErrorNote>}
            {googleError && <ErrorNote>{googleError}</ErrorNote>}
            {!!g.stuck?.length && (
              <div className="stack">
                <h3>Not in Google yet</h3>
                <ul className="plain-list">
                  {g.stuck.map((s, i) => (
                    <li key={i}>
                      <strong>{s.title ?? (s.removal ? "A deleted entry's event" : "An entry you can't see")}</strong>:{" "}
                      {s.parked ? "stopped trying. " : `tried ${s.attempts} ${s.attempts === 1 ? "time" : "times"}, trying again by itself. `}
                      {s.error}
                    </li>
                  ))}
                </ul>
                <Button busy={gm.busy} onClick={() => gm.run(() => api.post("/google/retry")).then((r) => r && toast("Tried again"))}>
                  Try these again
                </Button>
              </div>
            )}
            <div className="form-actions">
              {(can("integrations.manage") || can("entries.create")) && (
                <Button icon={RefreshCw} busy={gm.busy} onClick={() => gm.run(() => api.post("/google/sync")).then((r) => r && toast("Synced"))}>
                  Sync now
                </Button>
              )}
              {can("integrations.manage") && <ConfirmButton label="Disconnect" confirm="Disconnect Google? Events already copied stay in Google." onConfirm={() => gm.run(() => api.del("/google"))} />}
            </div>
            {can("integrations.manage") && (
              <form
                className="copy-row"
                onSubmit={(e) => {
                  e.preventDefault();
                  gm.run(() => api.put("/google", { calendar_id: calId })).then((r) => r && toast("Calendar changed"));
                }}
              >
                <input aria-label="Calendar ID" value={calId} onChange={(e) => setCalId(e.target.value)} />
                <Button type="submit">Use this calendar</Button>
              </form>
            )}
            {can("integrations.manage") && <p className="hint">Use "primary" for the account's main calendar, or a shared calendar's ID from its settings in Google Calendar. A dedicated studio calendar is cleaner.</p>}
            <ErrorNote>{gm.error}</ErrorNote>
          </div>
        )}
      </Section>
    </>
  );
}

interface Invite {
  id: number;
  email: string | null;
  role: string;
  created_at: string;
  expires_at: string;
  created_by_name: string;
  reset_for: string | null;
}

function People() {
  const { me } = useApp();
  const users = useQuery<User[]>("/users").data ?? [];
  const roleData = useQuery<{ roles: RoleDef[] }>("/roles").data;
  const roles = roleData?.roles ?? [];
  const roleName = (key: string) => roles.find((r) => r.key === key)?.name ?? key;
  // You can only hand out roles whose permissions your own role has.
  const grantable = (r: RoleDef) => r.permissions.every((p) => canPassOn(me, p));
  const positions = useQuery<{ positions: PositionDef[] }>("/positions").data?.positions;
  const invites = useQuery<Invite[]>("/invites").data ?? [];
  const [email, setEmail] = useState("");
  const [picked, setRole] = useState("member");
  const offered = roles.filter(grantable);
  const role = offered.some((r) => r.key === picked) ? picked : (offered[0]?.key ?? picked);
  const [link, setLink] = useState<{ url: string; label: string } | null>(null);
  const m = useMutation();

  const invite = async (e: FormEvent) => {
    e.preventDefault();
    const r = await m.run(() => api.post<{ url: string }>("/invites", { email: email || null, role }));
    if (r) {
      setLink({ url: r.url, label: email ? `Invite link for ${email}` : "Invite link (anyone with it can join once)" });
      setEmail("");
    }
  };

  const update = (u: User, patch: Partial<User>) =>
    m.run(() => api.put(`/users/${u.id}`, { name: u.name, title: u.title, role: u.role, disabled: u.disabled, expected_version: u.version, ...patch }), true);

  return (
    <>
      <Section title="Invite someone">
        <p className="muted">There's no email sending, so you get a link to pass on yourself. It works once and expires in 7 days.</p>
        <form className="invite-form" onSubmit={invite}>
          <input type="email" aria-label="Email (optional)" placeholder="Email (optional, locks the invite to it)" value={email} onChange={(e) => setEmail(e.target.value)} />
          <select aria-label="Role" value={role} onChange={(e) => setRole(e.target.value)}>
            {offered.map((r) => (
              <option key={r.key} value={r.key}>
                {r.description ? `${r.name}: ${r.description.replace(/\.$/, "").toLowerCase()}` : r.name}
              </option>
            ))}
          </select>
          <Button type="submit" variant="primary" icon={UserPlus} busy={m.busy}>
            Create invite link
          </Button>
        </form>
        {link && (
          <div className="link-reveal">
            <p className="hint">{link.label}. Copy it now: it won't be shown again.</p>
            <div className="copy-row">
              <input readOnly value={link.url} aria-label={link.label} onFocus={(e) => e.target.select()} />
              <Button icon={Copy} onClick={() => copy(link.url)}>
                Copy
              </Button>
            </div>
          </div>
        )}
        <ErrorNote>{m.error}</ErrorNote>
      </Section>

      {invites.length > 0 && (
        <Section title="Open links">
          <ul className="plain-list">
            {invites.map((i) => (
              <li key={i.id}>
                <span>
                  {i.reset_for ? `Password reset for ${i.reset_for}` : i.email ?? "Open invite"} · <Badge tone="muted">{roleName(i.role)}</Badge>
                  <span className="muted"> · by {i.created_by_name}, expires {timeAgo(i.expires_at).replace(" ago", "")}</span>
                </span>
                <IconButton icon={Trash2} label="Revoke link" onClick={() => m.run(() => api.del(`/invites/${i.id}`))} />
              </li>
            ))}
          </ul>
        </Section>
      )}

      <Section title={`People · ${users.filter((u) => !u.disabled).length} active`}>
        <div className="table-wrap">
          <table className="table people-table">
            <thead>
              <tr>
                <th>Person</th>
                <th>Role</th>
                <th className="hide-sm">Last sign-in</th>
                <th>
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {users.map((u) => (
                <tr key={u.id} className={u.disabled ? "is-disabled" : ""}>
                  <td>
                    <span className="person-cell">
                      <Avatar name={u.name} size={26} />
                      <span>
                        <span className="strong">{u.name}</span>
                        {u.disabled && <Badge tone="muted">Deactivated</Badge>}
                        <span className="cell-sub">{u.email}</span>
                        {u.positions.length > 0 && <span className="cell-sub">{u.positions.map((p) => p.name).join(", ")}</span>}
                      </span>
                    </span>
                  </td>
                  <td>
                    <select
                      aria-label={`Role of ${u.name}`}
                      value={u.role}
                      disabled={!roles.some((r) => r.key === u.role && grantable(r))}
                      onChange={(e) => update(u, { role: e.target.value })}
                    >
                      {roles
                        .filter((r) => grantable(r) || r.key === u.role)
                        .map((r) => (
                          <option key={r.key} value={r.key}>
                            {r.name}
                          </option>
                        ))}
                    </select>
                  </td>
                  <td className="hide-sm muted">{u.last_login_at ? timeAgo(u.last_login_at) : "Never"}</td>
                  <td className="actions-cell">
                    {u.id !== me.id && roles.some((r) => r.key === u.role && grantable(r)) && (
                      <>
                        {!u.disabled && seatsPassable(me, u, positions) && (
                          <Button
                            size="sm"
                            variant="ghost"
                            onClick={() => m.run(() => api.post<{ url: string }>(`/users/${u.id}/reset-link`)).then((r) => r && setLink({ url: r.url, label: `Password reset link for ${u.name}` }))}
                          >
                            Reset link
                          </Button>
                        )}
                        {u.disabled ? (
                          <Button size="sm" variant="ghost" onClick={() => update(u, { disabled: false })}>
                            Reactivate
                          </Button>
                        ) : (
                          membershipsPassable(me, u, positions) && (
                            <ConfirmButton label="Deactivate" confirm={`Deactivate ${u.name}? They're signed out at once.`} onConfirm={() => update(u, { disabled: true })} />
                          )
                        )}
                      </>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        <p className="hint">
          What each role can do is set under <NavLink to="/settings/roles">Roles</NavLink>. Team-only entries are visible to that team and to roles that can see every team's private entries.
        </p>
      </Section>
    </>
  );
}

const FIELD_TYPES: { value: FieldType; label: string }[] = [
  { value: "text", label: "Short text" },
  { value: "longtext", label: "Long text" },
  { value: "number", label: "Number" },
  { value: "date", label: "Date" },
  { value: "url", label: "Link" },
  { value: "select", label: "Choice" },
  { value: "checkbox", label: "Yes / no" },
  { value: "person", label: "Person" },
];

function InfoTypes() {
  const types = useQuery<InfoType[]>("/info-types").data ?? [];
  const [params, setParams] = useSearchParams();
  const editId = params.get("edit");
  const editing = editId === "new" ? null : types.find((t) => String(t.id) === editId);
  return (
    <>
      <Section
        title="Info types"
        action={
          editId === null && (
            <Button size="sm" icon={Plus} onClick={() => setParams({ edit: "new" })}>
              New info type
            </Button>
          )
        }
      >
        <p className="muted">Each type is a kind of info the studio keeps, with its own fields. For example: Tools and licences, Contacts, Reference games, Asset sources.</p>
        {editId !== null && (editId === "new" || editing) ? (
          <div className="inline-panel">
            <InfoTypeForm key={editId} type={editing ?? undefined} onDone={() => setParams({})} />
          </div>
        ) : (
          <ul className="plain-list">
            {types.map((t) => (
              <li key={t.id}>
                <span>
                  <strong>{t.name}</strong>
                  <span className="muted"> · {t.fields.length} fields · {t.entry_count} entries</span>
                </span>
                <Button size="sm" variant="ghost" onClick={() => setParams({ edit: String(t.id) })}>
                  Edit
                </Button>
              </li>
            ))}
            {types.length === 0 && <li className="muted">None yet.</li>}
          </ul>
        )}
      </Section>
    </>
  );
}

function InfoTypeForm({ type, onDone }: { type?: InfoType; onDone: () => void }) {
  const [name, setName] = useState(type?.name ?? "");
  const [description, setDescription] = useState(type?.description ?? "");
  const [fields, setFields] = useState<FieldDef[]>(type?.fields ?? [{ key: "", label: "", type: "text", options: [], required: false }]);
  const m = useMutation();
  const [version] = useState(type?.version);
  const setField = (i: number, patch: Partial<FieldDef>) => setFields((fs) => fs.map((f, j) => (j === i ? { ...f, ...patch } : f)));
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const body = { name, description, fields: fields.filter((f) => f.label.trim()), expected_version: version };
    const r = await m.run(() => (type ? api.put(`/info-types/${type.id}`, body) : api.post("/info-types", body)));
    if (r) {
      toast("Info type saved");
      onDone();
    }
  };
  return (
    <form className="stack" onSubmit={submit}>
      <div className="row-2">
        <Field label="Name">{(id) => <input id={id} required maxLength={60} value={name} onChange={(e) => setName(e.target.value)} placeholder="Tools and licences" autoFocus />}</Field>
        <Field label="Description">{(id) => <input id={id} value={description} onChange={(e) => setDescription(e.target.value)} placeholder="Software we use and when it renews" />}</Field>
      </div>
      <fieldset className="field-builder">
        <legend>Fields</legend>
        {fields.map((f, i) => (
          <div key={i} className="field-builder-row">
            <input aria-label="Field label" placeholder="Label" value={f.label} onChange={(e) => setField(i, { label: e.target.value })} />
            <select aria-label="Field type" value={f.type} onChange={(e) => setField(i, { type: e.target.value as FieldType })}>
              {FIELD_TYPES.map((t) => (
                <option key={t.value} value={t.value}>
                  {t.label}
                </option>
              ))}
            </select>
            {f.type === "select" && (
              <input aria-label="Choices, comma separated" placeholder="Choices, comma separated" value={f.options.join(", ")} onChange={(e) => setField(i, { options: e.target.value.split(",").map((s) => s.trim()) })} />
            )}
            <label className="check">
              <input type="checkbox" checked={f.required} onChange={(e) => setField(i, { required: e.target.checked })} />
              Required
            </label>
            <IconButton type="button" icon={Trash2} label="Remove field" onClick={() => setFields((fs) => fs.filter((_, j) => j !== i))} />
          </div>
        ))}
        <Button type="button" size="sm" variant="ghost" icon={Plus} onClick={() => setFields((fs) => [...fs, { key: "", label: "", type: "text", options: [], required: false }])}>
          Add field
        </Button>
      </fieldset>
      {type && <p className="hint">Renaming a field keeps its data. Removing one hides its values; they come back if you add a field with the same key.</p>}
      <ErrorNote>{m.error}</ErrorNote>
      <div className="form-actions">
        <Button type="submit" variant="primary" busy={m.busy}>
          Save info type
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
        {type && type.entry_count === 0 && (
          <ConfirmButton label="Delete" icon={Trash2} confirm="Delete this info type?" onConfirm={() => m.run(() => api.del(`/info-types/${type.id}`)).then((r) => r && onDone())} />
        )}
      </div>
    </form>
  );
}

function Roles() {
  const { me } = useApp();
  const { data } = useQuery<{ roles: RoleDef[]; permissions: PermissionDef[] }>("/roles");
  const [editing, setEditing] = useState<string | null>(null);
  const roles = data?.roles ?? [];
  const perms = data?.permissions ?? [];
  const grantable = (r: RoleDef) => r.permissions.every((p) => canPassOn(me, p));
  const m = useMutation();
  return (
    <>
      <Section
        title="Roles"
        action={
          editing !== "new" && (
            <Button size="sm" icon={Plus} onClick={() => setEditing("new")}>
              New role
            </Button>
          )
        }
      >
        <p className="muted">A role decides what someone can do. Admin, Member and Viewer come built in; add your own for jobs like Producer or Contractor, and tick what each may do.</p>
        {editing === "new" && (
          <div className="inline-panel">
            <RoleForm perms={perms} onDone={() => setEditing(null)} />
          </div>
        )}
        <ul className="role-list">
          {roles.map((r) => (
            <li key={r.key} className="role-item">
              {editing === r.key ? (
                <RoleForm role={r} perms={perms} onDone={() => setEditing(null)} />
              ) : (
                <>
                  <div className="role-head">
                    <strong>{r.name}</strong>
                    {r.builtin && <Badge tone="muted">Built in</Badge>}
                    <span className="muted">
                      {r.user_count} {r.user_count === 1 ? "person" : "people"}
                    </span>
                    <span className="grow" />
                    {!r.locked && grantable(r) && (
                      <Button size="sm" variant="ghost" onClick={() => setEditing(r.key)}>
                        Edit
                      </Button>
                    )}
                    {!r.builtin && grantable(r) && (
                      <ConfirmButton
                        label="Delete"
                        icon={Trash2}
                        confirm={`Delete ${r.name}? Unused invite links for it stop working.`}
                        onConfirm={() => m.run(() => api.del(`/roles/${r.key}`)).then((x) => x && toast("Role deleted"))}
                      />
                    )}
                  </div>
                  {r.description && <p className="role-desc">{r.description}</p>}
                  <p className="role-perms">
                    {r.locked
                      ? "Every permission, always."
                      : r.permissions.length
                        ? r.permissions.map((p) => perms.find((x) => x.key === p)?.label ?? p).join(" · ")
                        : "Read only."}
                  </p>
                </>
              )}
            </li>
          ))}
        </ul>
        <ErrorNote>{m.error}</ErrorNote>
        <p className="hint">Everyone can read anything shared with the whole studio. You can only give a role permissions your own role has, and only change roles that aren't more powerful than yours. What you can do through a position doesn't count: it ends with your term.</p>
      </Section>
    </>
  );
}

function RoleForm({ role, perms, onDone }: { role?: RoleDef; perms: PermissionDef[]; onDone: () => void }) {
  const { me } = useApp();
  const [name, setName] = useState(role?.name ?? "");
  const [description, setDescription] = useState(role?.description ?? "");
  const [chosen, setChosen] = useState<Permission[]>(role?.permissions ?? (["entries.create", "comments.add"] as const).filter((p) => canPassOn(me, p)));
  const [version] = useState(role?.version);
  const m = useMutation();
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const body = { name, description, permissions: chosen, expected_version: version };
    const r = await m.run(() => (role ? api.put(`/roles/${role.key}`, body) : api.post("/roles", body)));
    if (r) {
      toast(role ? "Role saved" : "Role created");
      onDone();
    }
  };
  return (
    <form className="stack" onSubmit={submit}>
      <div className="row-2">
        <Field label="Name" hint={role?.builtin ? "Built-in roles keep their name." : undefined}>
          {(id) => <input id={id} required maxLength={40} value={name} disabled={role?.builtin} onChange={(e) => setName(e.target.value)} autoFocus={!role} placeholder="Producer" />}
        </Field>
        <Field label="What it's for">
          {(id) => <input id={id} maxLength={200} value={description} onChange={(e) => setDescription(e.target.value)} placeholder="Runs the schedule and the teams" />}
        </Field>
      </div>
      <PermissionPicker me={me} legend="What people with this role can do" perms={perms} chosen={chosen} onChange={setChosen} />
      <ErrorNote>{m.error}</ErrorNote>
      <div className="form-actions">
        <Button type="submit" variant="primary" busy={m.busy}>
          {role ? "Save role" : "Create role"}
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

/** How the server is doing, counted since it started. */
function ServerStatus() {
  const { data: s, error } = useQuery<ServerCounts>("/admin/server");
  if (error) return <ErrorNote>{error.message}</ErrorNote>;
  if (!s) return <Skeleton rows={6} />;
  const lane = (l: DbLane) => `${l.done.toLocaleString()} done, ${l.waiting} waiting now, ${l.average_wait_ms} ms average wait, ${l.longest_wait_ms} ms longest, ${l.refused} turned away`;
  const rows: [string, string][] = [
    ["Running since", `${new Date(s.started_at).toLocaleString()} (version ${s.version})`],
    ["Requests answered", s.requests.toLocaleString()],
    ["Refused, over a limit", s.refused_over_limit.toLocaleString()],
    ["Refused, too busy", s.refused_busy.toLocaleString()],
    ["Went wrong", s.errors.toLocaleString()],
    ["Background work that failed", s.worker_errors.toLocaleString()],
    ["Saving", lane(s.database.write)],
    ...(s.database.read ? [["Reading", lane(s.database.read)] as [string, string]] : []),
  ];
  return (
    <Section title="Server">
      <p className="muted">Counted since the server started. If something went wrong, the reason is in the server's log.</p>
      <dl className="info-dl">
        {rows.map(([name, value]) => (
          <div key={name}>
            <dt>{name}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
    </Section>
  );
}

function DataSettings() {
  return (
    <Section title="Export">
      <p className="muted">
        Download everything people entered as one JSON file: entries, comments, readings, teams and history. Passwords, sign-in tokens and the Google token are left out. Keep the file somewhere private: it is real studio data and must never be committed to a repo.
      </p>
      <a className="btn btn-secondary btn-md" href="/api/admin/export" download>
        <Download size={16} aria-hidden /> Download export
      </a>
    </Section>
  );
}
