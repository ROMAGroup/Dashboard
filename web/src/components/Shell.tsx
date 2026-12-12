import { useEffect, useRef, useState, type ReactNode } from "react";
import { NavLink, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import {
  Activity,
  Bot,
  CalendarRange,
  ChevronDown,
  CircleGauge,
  GanttChart,
  LifeBuoy,
  History as HistoryIcon,
  Info,
  Landmark,
  LayoutDashboard,
  LogOut,
  Menu as MenuIcon,
  NotebookPen,
  Plus,
  Search,
  Settings as SettingsIcon,
  Target,
  Users,
  UsersRound,
  WifiOff,
  X,
} from "lucide-react";
import { api, clearCache } from "../api";
import { useApp } from "../context";
import { CREATE_ORDER, KINDS } from "../lib/kinds";
import { Avatar, Button, Dot, IconButton, Menu, MenuItem } from "./ui";
import { EntryPanel } from "./EntryPanel";
import { Palette } from "./Palette";
import { useOnline, useRefreshOnReturn } from "../lib/pwa";

/** "g" then one of these keys jumps to a page, like in many web apps. */
export const GO_KEYS: Record<string, { to: string; label: string }> = {
  o: { to: "/", label: "Overview" },
  t: { to: "/timeline", label: "Timeline" },
  c: { to: "/calendar", label: "Calendar" },
  n: { to: "/notes", label: "Notes" },
  m: { to: "/meetings", label: "Meetings" },
  g: { to: "/goals", label: "Goals" },
  r: { to: "/monitors", label: "Monitors" },
  h: { to: "/history", label: "History" },
  s: { to: "/settings", label: "Settings" },
};

const NAV = [
  { to: "/", label: "Overview", icon: LayoutDashboard, end: true },
  { to: "/timeline", label: "Timeline", icon: GanttChart },
  { to: "/calendar", label: "Calendar", icon: CalendarRange },
  { to: "/projects", label: "Software health", icon: Activity },
  { to: "/agents", label: "Agents", icon: Bot },
  { to: "/governance", label: "Governance", icon: Landmark },
];
const LIBRARY = [
  { to: "/notes", label: "Notes", icon: NotebookPen },
  { to: "/meetings", label: "Meetings", icon: Users },
  { to: "/goals", label: "Goals", icon: Target },
  { to: "/monitors", label: "Monitors", icon: CircleGauge },
  { to: "/info", label: "Info", icon: Info },
  { to: "/history", label: "History", icon: HistoryIcon },
];

export function Shell({ children }: { children: ReactNode }) {
  const { me, can, meta, teams, lens, setLens, openNew, team } = useApp();
  const [navOpen, setNavOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [params] = useSearchParams();
  const location = useLocation();
  const navigate = useNavigate();
  const panelOpen = params.has("e") || params.has("new");
  const online = useOnline();
  const goPending = useRef(0);
  useRefreshOnReturn();

  useEffect(() => setNavOpen(false), [location.pathname]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement;
      const typing = t.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName);
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPaletteOpen((o) => !o);
      } else if (!typing && !e.metaKey && !e.ctrlKey && !e.altKey) {
        const key = e.key.toLowerCase();
        if (goPending.current && Date.now() - goPending.current < 1200 && GO_KEYS[key]) {
          e.preventDefault();
          goPending.current = 0;
          navigate(GO_KEYS[key].to);
          return;
        }
        goPending.current = 0;
        if (key === "g" && !e.shiftKey) {
          goPending.current = Date.now();
        } else if (e.key === "?") {
          e.preventDefault();
          navigate("/help/more");
        } else if (e.key === "/") {
          e.preventDefault();
          setPaletteOpen(true);
        } else if (e.key === "n" && can("entries.create")) {
          e.preventDefault();
          openNew("note");
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [openNew, can, navigate]);

  const lensTeam = team(lens);
  const myTeams = teams.filter((t) => me.teams.some((m) => m.team_id === t.id));
  const otherTeams = teams.filter((t) => !me.teams.some((m) => m.team_id === t.id));

  const signOut = async () => {
    await api.post("/auth/logout").catch(() => undefined);
    clearCache();
    navigate("/");
  };

  return (
    <div className={`shell ${navOpen ? "nav-open" : ""}`}>
      <a className="skip-link" href="#main">
        Skip to content
      </a>
      <aside className="sidebar" aria-label="Main navigation">
        <div className="sidebar-head">
          <img src="/favicon.svg" alt="" width={24} height={24} />
          <span className="studio-name">{meta.studio_name}</span>
          <IconButton icon={X} label="Close navigation" className="only-mobile" onClick={() => setNavOpen(false)} />
        </div>
        {can("entries.create") && (
          <Menu
            trigger={({ toggle, open, id }) => (
              <Button variant="primary" icon={Plus} className="new-btn" onClick={toggle} aria-expanded={open} aria-controls={id} aria-haspopup="menu">
                New
                <kbd className="kbd-hint" aria-hidden>
                  N
                </kbd>
              </Button>
            )}
          >
            {(close) =>
              CREATE_ORDER.map((k) => (
                <MenuItem
                  key={k}
                  icon={KINDS[k].icon}
                  hint={KINDS[k].hint}
                  onSelect={() => {
                    close();
                    openNew(k, lens ? { team_id: String(lens) } : {});
                  }}
                >
                  {KINDS[k].label}
                </MenuItem>
              ))
            }
          </Menu>
        )}
        <nav className="nav">
          {NAV.map((n) => (
            <NavLink key={n.to} to={n.to} end={n.end} className="nav-link">
              <n.icon size={17} aria-hidden />
              {n.label}
            </NavLink>
          ))}
          <p className="nav-heading">Library</p>
          {LIBRARY.map((n) => (
            <NavLink key={n.to} to={n.to} className="nav-link">
              <n.icon size={17} aria-hidden />
              {n.label}
            </NavLink>
          ))}
          <p className="nav-heading">
            <NavLink to="/teams" className="nav-heading-link">
              Teams
            </NavLink>
          </p>
          {[...myTeams, ...otherTeams].map((t) => (
            <NavLink key={t.id} to={`/teams/${t.id}`} className="nav-link">
              <Dot color={t.color} />
              <span className="truncate">{t.name}</span>
            </NavLink>
          ))}
          {teams.length === 0 && (
            <NavLink to="/teams" className="nav-link nav-muted">
              <UsersRound size={17} aria-hidden />
              {can("teams.manage") ? "Create a team" : "No teams yet"}
            </NavLink>
          )}
        </nav>
        <div className="sidebar-foot">
          <NavLink to="/help" className="nav-link help-link">
            <LifeBuoy size={17} aria-hidden />
            Help and guide
          </NavLink>
          <Menu
            align="start"
            trigger={({ toggle, open, id }) => (
              <button className="me-btn" onClick={toggle} aria-expanded={open} aria-controls={id} aria-haspopup="menu">
                <Avatar name={me.name} size={28} />
                <span className="me-text">
                  <span className="truncate">{me.name}</span>
                  <span className="me-role">{me.role_name}</span>
                </span>
                <ChevronDown size={16} aria-hidden />
              </button>
            )}
          >
            {(close) => (
              <>
                <MenuItem
                  icon={SettingsIcon}
                  onSelect={() => {
                    close();
                    navigate("/settings");
                  }}
                >
                  Settings
                </MenuItem>
                <MenuItem icon={LogOut} onSelect={signOut}>
                  Sign out
                </MenuItem>
              </>
            )}
          </Menu>
        </div>
      </aside>
      <div className="scrim only-mobile" onClick={() => setNavOpen(false)} aria-hidden />

      <div className="main-col">
        <header className="topbar">
          <button className="search-trigger" onClick={() => setPaletteOpen(true)}>
            <Search size={16} aria-hidden />
            <span>Search or jump to…</span>
            <kbd aria-hidden>{navigator.platform.includes("Mac") ? "⌘K" : "Ctrl K"}</kbd>
          </button>
          <LensPicker />
        </header>
        {lensTeam && (
          <div className="lens-bar" role="status">
            <Dot color={lensTeam.color} />
            <span>
              Showing what's relevant to <strong>{lensTeam.name}</strong>
              {lensTeam.followed_tags.length > 0 && <span className="lens-tags"> · assigned to it, or tagged {lensTeam.followed_tags.map((t) => `#${t}`).join(", ")}</span>}
            </span>
            <Button size="sm" variant="ghost" icon={X} onClick={() => setLens(null)}>
              Show everything
            </Button>
          </div>
        )}
        {!online && (
          <div className="offline-bar" role="status">
            <WifiOff size={16} aria-hidden />
            <span>You're offline. You can read what's already open; changes will fail until you reconnect.</span>
          </div>
        )}
        <main id="main" className="main" tabIndex={-1}>
          {children}
        </main>
      </div>
      <TabBar onSearch={() => setPaletteOpen(true)} onMenu={() => setNavOpen(true)} />
      {panelOpen && <EntryPanel />}
      {paletteOpen && <Palette onClose={() => setPaletteOpen(false)} />}
    </div>
  );
}

/** Phone-only bar along the bottom edge, where thumbs reach. */
function TabBar({ onSearch, onMenu }: { onSearch: () => void; onMenu: () => void }) {
  const { can, openNew, lens } = useApp();
  return (
    <nav className="tabbar only-mobile" aria-label="Quick navigation">
      <NavLink to="/" end className="tab">
        <LayoutDashboard size={20} aria-hidden />
        <span>Overview</span>
      </NavLink>
      <NavLink to="/calendar" className="tab">
        <CalendarRange size={20} aria-hidden />
        <span>Calendar</span>
      </NavLink>
      {can("entries.create") && (
        <Menu
          align="center"
          side="above"
          trigger={({ toggle, open, id }) => (
            <button className="tab tab-new" onClick={toggle} aria-expanded={open} aria-controls={id} aria-haspopup="menu">
              <span className="tab-new-mark">
                <Plus size={20} aria-hidden />
              </span>
              <span>New</span>
            </button>
          )}
        >
          {(close) =>
            CREATE_ORDER.map((k) => (
              <MenuItem
                key={k}
                icon={KINDS[k].icon}
                onSelect={() => {
                  close();
                  openNew(k, lens ? { team_id: String(lens) } : {});
                }}
              >
                {KINDS[k].label}
              </MenuItem>
            ))
          }
        </Menu>
      )}
      <button className="tab" onClick={onSearch}>
        <Search size={20} aria-hidden />
        <span>Search</span>
      </button>
      <button className="tab" onClick={onMenu}>
        <MenuIcon size={20} aria-hidden />
        <span>More</span>
      </button>
    </nav>
  );
}

function LensPicker() {
  const { teams, lens, setLens, team, me } = useApp();
  if (teams.length === 0) return null;
  const current = team(lens);
  return (
    <Menu
      align="end"
      trigger={({ toggle, open, id }) => (
        <button className="lens-btn" onClick={toggle} aria-expanded={open} aria-controls={id} aria-haspopup="menu" title="Choose whose view to see">
          {current ? <Dot color={current.color} /> : <UsersRound size={16} aria-hidden />}
          <span className="truncate">{current ? current.name : "Everything"}</span>
          <ChevronDown size={15} aria-hidden />
        </button>
      )}
    >
      {(close) => (
        <>
          <MenuItem
            icon={LayoutDashboard}
            hint="All studio info combined"
            onSelect={() => {
              setLens(null);
              close();
            }}
          >
            Everything
          </MenuItem>
          {teams.map((t) => (
            <MenuItem
              key={t.id}
              hint={me.teams.some((m) => m.team_id === t.id) ? "You're in this team" : undefined}
              onSelect={() => {
                setLens(t.id);
                close();
              }}
            >
              <Dot color={t.color} /> {t.name}
            </MenuItem>
          ))}
        </>
      )}
    </Menu>
  );
}
