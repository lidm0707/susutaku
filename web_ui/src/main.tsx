import React, { useEffect } from "react";
import { useState } from "react";
import ReactDOM from "react-dom/client";
import { BrowserRouter, Navigate, Route, Routes, useNavigate } from "react-router-dom";
import ChatModal, { CHAT_PARAM, use_chat_docked } from "./components/ChatModal.jsx";
import AgentSettings from "./features/agents/AgentSettings.jsx";
import Task from "./pages/Task.jsx";
import Login from "./pages/Login.jsx";
import Settings from "./pages/Settings.jsx";
import Sandbox from "./pages/Sandbox.jsx";
import Attachments from "./pages/Attachments.jsx";
import Routines from "./pages/Routines.tsx";
import Approvals from "./pages/Approvals.tsx";
import Experience from "./pages/Experience.tsx";
import Loops from "./pages/Loops.tsx";
import Artifacts from "./pages/Artifacts.tsx";
import Wallet from "./pages/Wallet.tsx";
import Files from "./pages/Files.tsx";
import { get_token, set_query_param } from "./lib.js";
import { Toaster } from "./ui/Toast.jsx";
import VoiceCaption from "./features/voice/VoiceCaption.tsx";
import Dot from "./features/dot/Dot.tsx";
import { use_dot, type DotTarget } from "./features/dot/use_dot.ts";
import SideNav from "./components/SideNav.tsx";
import { WorkspaceProvider } from "./components/WorkspaceContext.tsx";
import { ProjectProvider } from "./components/ProjectContext.tsx";
import "./styles.css";

function RequireAuth({ children }: { children: React.ReactNode }) {
  if (!get_token()) return <Navigate to={`/${window.location.search}`} replace />;
  return <>{children}</>;
}

function App() {
  const nav = useNavigate();
  const [chat_open, set_chat_open] = useState(
    () => new URLSearchParams(window.location.search).has(CHAT_PARAM),
  );
  const docked = use_chat_docked();
  const dot = use_dot();
  const [dot_target, set_dot_target] = useState<DotTarget | null>(null);
  useEffect(() => {
    const onUnauthorized = () => {
      if (window.location.pathname !== "/") nav("/", { replace: true });
    };
    window.addEventListener("susutaku:unauthorized", onUnauthorized);
    return () => window.removeEventListener("susutaku:unauthorized", onUnauthorized);
  }, [nav]);
  return (
    <WorkspaceProvider>
      <ProjectProvider>
        <div className="bg-art" aria-hidden="true">
          {/* the mascot dozes off, sleeps, and wakes with a start — on a loop */}
          <div className="bg-figure">
            <span className="bg-layer bg-base" />
            <span className="bg-layer bg-antenna" />
            <span className="bg-layer bg-hearts" />
            <span className="bg-layer bg-orb" />
            <span className="bg-face">
              <span className="bg-face-half" />
              <span className="bg-face-closed" />
            </span>
            <span className="bg-screen" />
            <span className="bg-steam">
              <span />
              <span />
              <span />
            </span>
            <span className="bg-zzz">
              <span>z</span>
              <span>z</span>
              <span>Z</span>
            </span>
          </div>
        </div>
        <div className={chat_open && docked ? "chat-dock-main" : ""}>
        <Routes>
        <Route path="/" element={<Login />} />
        <Route path="/login" element={<Navigate to="/" replace />} />
        <Route path="/chat" element={<Navigate to={`/task${window.location.search}`} replace />} />
        <Route path="/models" element={<Navigate to="/task" replace />} />
        <Route path="/task" element={<RequireAuth><Task /></RequireAuth>} />
        <Route path="/routine" element={<Navigate to="/routines" replace />} />
        <Route path="/routines" element={<RequireAuth><Routines /></RequireAuth>} />
        <Route path="/loops" element={<RequireAuth><Loops /></RequireAuth>} />
        <Route path="/approvals" element={<RequireAuth><Approvals /></RequireAuth>} />
        <Route path="/experience" element={<RequireAuth><Experience /></RequireAuth>} />
        <Route path="/attachments" element={<RequireAuth><Attachments /></RequireAuth>} />
        <Route path="/agents" element={<RequireAuth><AgentSettings /></RequireAuth>} />
        <Route path="/artifacts" element={<RequireAuth><Artifacts /></RequireAuth>} />
        <Route path="/wallet" element={<RequireAuth><Wallet /></RequireAuth>} />
        <Route path="/files" element={<RequireAuth><Files /></RequireAuth>} />

        <Route path="/settings" element={<RequireAuth><Settings /></RequireAuth>} />
        <Route path="/sandbox" element={<RequireAuth><Sandbox /></RequireAuth>} />
        <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
        </div>
        <SideNav
          on_chat={() => {
            if (chat_open) set_query_param(CHAT_PARAM, null);
            set_chat_open(!chat_open);
          }}
          chat_open={chat_open}
          shifted={chat_open && docked}
        />
        <Dot
          dot={dot}
          chat_open={chat_open}
          shifted={chat_open && docked}
          on_open={(thread_id) => {
            set_dot_target({ thread_id });
            set_chat_open(true);
          }}
        />
        <ChatModal dot={dot} target={dot_target} open={chat_open} on_close={() => { set_chat_open(false); set_query_param(CHAT_PARAM, null); }} />
        </ProjectProvider>
      <VoiceCaption />
      <Toaster />
    </WorkspaceProvider>
  );
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <BrowserRouter>
      <App />
    </BrowserRouter>
  </React.StrictMode>
);
