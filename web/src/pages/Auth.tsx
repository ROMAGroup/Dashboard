// Sign-in, first-run setup and invite screens: the only screens outside the app shell.

import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import { api, ApiError, clearCache } from "../api";
import { Button, ErrorNote, Field } from "../components/ui";

const MIN_PW = 12;

function AuthFrame({ studio, title, lead, children }: { studio: string; title: string; lead?: ReactNode; children: ReactNode }) {
  return (
    <main className="auth">
      <div className="auth-card">
        <div className="auth-brand">
          <img src="/favicon.svg" alt="" width={28} height={28} />
          <span>{studio}</span>
        </div>
        <h1>{title}</h1>
        {lead && <p className="auth-lead">{lead}</p>}
        {children}
      </div>
    </main>
  );
}

function useSubmit() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (fn: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
      clearCache();
    } catch (e) {
      setError(e instanceof ApiError ? e.message : "Something went wrong.");
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run };
}

function PasswordField({ value, onChange, label = "Password", autoComplete = "new-password" }: { value: string; onChange: (v: string) => void; label?: string; autoComplete?: string }) {
  const short = autoComplete === "new-password" && value.length > 0 && value.length < MIN_PW;
  return (
    <Field label={label} hint={autoComplete === "new-password" ? `At least ${MIN_PW} characters. A short sentence works well.` : undefined} error={short ? `${MIN_PW - value.length} more characters` : null}>
      {(id) => (
        <input id={id} type="password" required minLength={autoComplete === "new-password" ? MIN_PW : undefined} autoComplete={autoComplete} value={value} onChange={(e) => onChange(e.target.value)} />
      )}
    </Field>
  );
}

export function SignIn({ studio }: { studio: string }) {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const { busy, error, run } = useSubmit();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    run(() => api.post("/auth/login", { email, password }));
  };
  return (
    <AuthFrame studio={studio} title="Sign in" lead="The studio dashboard. Accounts are by invite from an admin.">
      <form onSubmit={submit} className="stack">
        <Field label="Email">{(id) => <input id={id} type="email" required autoComplete="username" autoFocus value={email} onChange={(e) => setEmail(e.target.value)} />}</Field>
        <PasswordField value={password} onChange={setPassword} autoComplete="current-password" />
        <ErrorNote>{error}</ErrorNote>
        <Button variant="primary" type="submit" busy={busy}>
          Sign in
        </Button>
        <p className="auth-foot">Forgot your password? Ask an admin for a reset link.</p>
      </form>
    </AuthFrame>
  );
}

export function Setup({ studio }: { studio: string }) {
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const { busy, error, run } = useSubmit();
  const submit = (e: FormEvent) => {
    e.preventDefault();
    run(() => api.post("/setup", { code, name, email, password }));
  };
  return (
    <AuthFrame
      studio={studio}
      title="Set up the dashboard"
      lead={<>No accounts exist yet. The person running the server can find a setup code in its log. Enter it to create the first admin account.</>}
    >
      <form onSubmit={submit} className="stack">
        <Field label="Setup code" hint="Looks like ABCDE-FGHJK-LMNPQ-RSTUV.">
          {(id) => <input id={id} required autoComplete="off" spellCheck={false} className="mono-input" value={code} onChange={(e) => setCode(e.target.value)} autoFocus />}
        </Field>
        <Field label="Your name">{(id) => <input id={id} required autoComplete="name" value={name} onChange={(e) => setName(e.target.value)} />}</Field>
        <Field label="Email">{(id) => <input id={id} type="email" required autoComplete="username" value={email} onChange={(e) => setEmail(e.target.value)} />}</Field>
        <PasswordField value={password} onChange={setPassword} />
        <ErrorNote>{error}</ErrorNote>
        <Button variant="primary" type="submit" busy={busy}>
          Create admin account
        </Button>
      </form>
    </AuthFrame>
  );
}

interface InviteInfo {
  valid: boolean;
  email?: string | null;
  role?: string;
  reset_for?: { name: string; email: string } | null;
}

export function Invite() {
  // The token lives in the URL fragment, which browsers never send to servers or in Referer headers.
  const [token] = useState(() => window.location.hash.slice(1));
  const [info, setInfo] = useState<InviteInfo | null>(null);
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const { busy, error, run } = useSubmit();
  const navigate = useNavigate();

  useEffect(() => {
    if (!token) {
      setInfo({ valid: false });
      return;
    }
    api.post<InviteInfo>("/invites/lookup", { token }).then(setInfo, () => setInfo({ valid: false }));
  }, [token]);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    run(async () => {
      await api.post("/invites/accept", { token, name, email, password });
      history.replaceState(null, "", "/");
      navigate("/", { replace: true });
    });
  };

  if (!info) return <div className="boot"><span className="boot-mark" aria-label="Loading" /></div>;
  if (!info.valid)
    return (
      <AuthFrame studio="Dashboard" title="This link doesn't work" lead="It may have expired or already been used. Ask an admin for a new one.">
        <Button onClick={() => navigate("/")}>Go to sign in</Button>
      </AuthFrame>
    );
  if (info.reset_for)
    return (
      <AuthFrame studio="Dashboard" title="Choose a new password" lead={<>For {info.reset_for.name} ({info.reset_for.email}). Every other session will be signed out.</>}>
        <form onSubmit={submit} className="stack">
          <PasswordField value={password} onChange={setPassword} label="New password" />
          <ErrorNote>{error}</ErrorNote>
          <Button variant="primary" type="submit" busy={busy}>
            Save and sign in
          </Button>
        </form>
      </AuthFrame>
    );
  return (
    <AuthFrame studio="Dashboard" title="Join the studio dashboard" lead={<>You've been invited as {info.role === "viewer" ? "a viewer (read only)" : `a${info.role === "admin" ? "n" : ""} ${info.role}`}.</>}>
      <form onSubmit={submit} className="stack">
        <Field label="Your name">{(id) => <input id={id} required autoComplete="name" value={name} onChange={(e) => setName(e.target.value)} autoFocus />}</Field>
        {info.email ? (
          <Field label="Email">{(id) => <input id={id} value={info.email ?? ""} readOnly />}</Field>
        ) : (
          <Field label="Email">{(id) => <input id={id} type="email" required autoComplete="username" value={email} onChange={(e) => setEmail(e.target.value)} />}</Field>
        )}
        <PasswordField value={password} onChange={setPassword} />
        <ErrorNote>{error}</ErrorNote>
        <Button variant="primary" type="submit" busy={busy}>
          Create account
        </Button>
      </form>
    </AuthFrame>
  );
}
