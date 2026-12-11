import { Navigate, Route, Routes, useLocation, useParams } from "react-router-dom";
import { PreferencesPage } from "./pages/PreferencesPage";
import { useAuth } from "./auth/AuthContext";
import { Layout } from "./components/Layout";
import { Login } from "./pages/Login";
import { Index } from "./pages/Index";
import { ImageSetPage } from "./pages/ImageSetPage";
import { JobsPage } from "./pages/JobsPage";
import { AdminPage } from "./pages/AdminPage";
import { InvitePage } from "./pages/InvitePage";
import { MprPage } from "./pages/MprPage";
import { ViewerPage } from "./pages/ViewerPage";
import { StudiesPage } from "./pages/StudiesPage";
import { StudyPage } from "./pages/StudyPage";
import { TableEditorPage } from "./pages/TableEditorPage";
import { GlobalShortcuts } from "./components/GlobalShortcuts";
import { WelcomeGate } from "./components/WelcomeDialog";

export function App() {
  const { user, loading, impersonator, stopImpersonating } = useAuth();
  if (loading) return <div className="splash">Loading…</div>;
  if (!user) {
    return (
      <Routes>
        <Route path="invite/:token" element={<InvitePage />} />
        <Route path="*" element={<Login />} />
      </Routes>
    );
  }
  return (
    <>
    {impersonator && (
      <div className="impersonation-banner" role="status" data-testid="impersonation-banner">
        Viewing as <b>{user.username}</b> — you are {impersonator.username || "the administrator"}
        <button className="btn small" onClick={() => void stopImpersonating()} data-testid="stop-impersonating">
          Back to my account
        </button>
      </div>
    )}
    <WelcomeGate />
    <GlobalShortcuts />
    <Routes>
      <Route element={<Layout />}>
        <Route index element={<Index />} />
        <Route path="sets/:setId" element={<ImageSetPage />} />
        <Route path="sets/:setId/tables" element={<TablesRedirect />} />
        <Route path="tables/:tableId" element={<TableEditorPage />} />
        <Route path="images/imageset/:setId" element={<OldSetLink />} />
        <Route path="admin" element={<AdminPage />} />
        <Route path="jobs" element={<JobsPage />} />
        <Route path="studies" element={<StudiesPage />} />
        <Route path="preferences" element={<PreferencesPage />} />
        <Route path="invite/:token" element={<InvitePage />} />
      </Route>
      {/* the viewer is full-bleed and has its own chrome */}
      <Route path="images/:imageId" element={<ViewerPage />} />
      <Route path="images/:imageId/planes" element={<MprPage />} />
      <Route path="studies/:studyId" element={<StudyPage />} />
      <Route path="annotations/:imageId" element={<OldViewerLink />} />
      <Route path="*" element={<Navigate to="/" replace />} />
    </Routes>
    </>
  );
}

/** Links of the old EXACT (`/images/imageset/<id>/`) open the image set. */
function TablesRedirect() {
  const { setId } = useParams();
  return <Navigate to={`/sets/${setId}?tab=tables`} replace />;
}

function OldSetLink() {
  const { setId } = useParams();
  return <Navigate to={`/sets/${setId}`} replace />;
}

/** Links of the old EXACT (`/annotations/<image>/?frame=..&xmin=..&ymin=..&xmax=..&ymax=..`) open the viewer on the same view. */
function OldViewerLink() {
  const { imageId } = useParams();
  const { search } = useLocation();
  return <Navigate to={`/images/${imageId}${search}`} replace />;
}
