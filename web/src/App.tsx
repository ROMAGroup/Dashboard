import { useEffect } from "react";
import { Navigate, Route, Routes, useLocation } from "react-router-dom";
import { clearCache, useQuery } from "./api";
import { AppProvider } from "./context";
import { Shell } from "./components/Shell";
import { Toasts } from "./components/ui";
import type { Me, Meta } from "./types";
import { SignIn, Setup, Invite } from "./pages/Auth";
import { Overview } from "./pages/Overview";
import { Timeline } from "./pages/Timeline";
import { CalendarPage } from "./pages/Calendar";
import { KindList } from "./pages/KindList";
import { Goals } from "./pages/Goals";
import { Monitors } from "./pages/Monitors";
import { InfoPage } from "./pages/Info";
import { History } from "./pages/History";
import { Teams, TeamPage } from "./pages/Teams";
import { Settings } from "./pages/Settings";
import { Search } from "./pages/Search";
import { Projects, ProjectPage } from "./pages/Projects";
import { Governance } from "./pages/Governance";
import { Agents } from "./pages/Agents";
import { Help } from "./pages/Help";

export function App() {
  const meta = useQuery<Meta>("/meta");
  const me = useQuery<Me>(meta.data && !meta.data.needs_setup ? "/auth/me" : null);
  const location = useLocation();

  useEffect(() => {
    const onOut = () => {
      clearCache();
    };
    window.addEventListener("roma:signed-out", onOut);
    return () => window.removeEventListener("roma:signed-out", onOut);
  }, []);

  useEffect(() => {
    if (meta.data) document.title = `${meta.data.studio_name} Dashboard`;
  }, [meta.data]);

  if (location.pathname === "/invite") return <><Invite /><Toasts /></>;
  if (!meta.data) return <Boot error={meta.error?.message} />;
  if (meta.data.needs_setup) return <Setup studio={meta.data.studio_name} />;
  if (me.loading && !me.data) return <Boot />;
  if (!me.data) return <SignIn studio={meta.data.studio_name} />;

  return (
    <AppProvider me={me.data} meta={meta.data}>
      <Shell>
        <Routes>
          <Route path="/" element={<Overview />} />
          <Route path="/timeline" element={<Timeline />} />
          <Route path="/calendar" element={<CalendarPage />} />
          <Route path="/notes" element={<KindList kind="note" />} />
          <Route path="/meetings" element={<KindList kind="meeting" />} />
          <Route path="/goals" element={<Goals />} />
          <Route path="/monitors" element={<Monitors />} />
          <Route path="/info" element={<InfoPage />} />
          <Route path="/info/:typeId" element={<InfoPage />} />
          <Route path="/history" element={<History />} />
          <Route path="/governance" element={<Governance />} />
          <Route path="/agents" element={<Agents />} />
          <Route path="/teams" element={<Teams />} />
          <Route path="/teams/:id" element={<TeamPage />} />
          <Route path="/projects" element={<Projects />} />
          <Route path="/projects/:slug/*" element={<ProjectPage />} />
          <Route path="/help" element={<Help />} />
          <Route path="/help/:slug" element={<Help />} />
          <Route path="/search" element={<Search />} />
          <Route path="/settings/*" element={<Settings />} />
          <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
      </Shell>
      <Toasts />
    </AppProvider>
  );
}

function Boot({ error }: { error?: string }) {
  return (
    <div className="boot" aria-busy={!error}>
      {error ? <p className="error-note">{error}</p> : <span className="boot-mark" aria-label="Loading" />}
    </div>
  );
}
