import { MotionConfig } from "motion/react";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./theme/tokens.css";
import "./styles/message.css";
import "./index.css";
import "./styles/ui.css";
import "./styles/buttons.css";
import "./styles/appearance.css";
import "./styles/fork-search.css";
import "./styles/files-mentions.css";
import "./styles/streaming-tools.css";
import "./styles/tool-timeline.css";
import "./styles/subagent-timeline.css";
import "./styles/attachments.css";
import "./styles/responsive-settings.css";
import "./styles/workspace-obs.css";
import "./styles/workspace-workbench.css";
import "./styles/workspace-workbench-nav.css";
import "./styles/workspace-workbench-git.css";
import "./styles/command-palette.css";
import "./styles/entity-picker.css";
import "./styles/quoting.css";
import "./styles/context-breakdown.css";
import "./styles/widgets-reusable.css";
import "./styles/widgets-intelligent.css";
import "./styles/media-cards.css";
import "./styles/session-actions.css";
import "./styles/approval-rules.css";
import "./styles/sandbox.css";
import "./styles/canvas.css";
import "./styles/citations.css";
import "./styles/history-branches.css";
import "./styles/compaction.css";
import "./styles/projects.css";
import "./styles/project-knowledge.css";
import "./styles/ssh.css";
import "./styles/stickers.css";
import "./styles/provider-tuning.css";
import "./styles/acp.css";
import "./styles/acp-phase3.css";
import "./styles/session-goal.css";
import "./styles/plan-mode.css";
import "./styles/handoff.css";
import "./styles/private-chat.css";
import "./styles/automation.css";
import "./styles/notifications.css";
import "./styles/terminal.css";
import "./styles/worktrees.css";
import "./styles/desktop-tray.css";
import "./styles/waiting-status.css";
import "./styles/session-notices.css";
import "./styles/composer-dock.css";
import "./styles/mcp-extensions.css";
import "./styles/mission-control.css";
import "./styles/sidebar.css";
import "./styles/everyday.css";
import "./styles/bot-stage.css";
import "./styles/responsive-mobile.css";
import "./styles/chat-header.css";
import "./styles/backup.css";
import "./styles/share.css";
import "./styles/token-field.css";
import "./styles/library.css";
import "./styles/pane-bar.css";
import "./styles/library-quick.css";
import "./styles/library-refs.css";
import "./styles/chat-scene.css";
import "./styles/skill-history.css";
import "./styles/split-view.css";
import "./styles/surfaces.css";
import "./styles/pane-slide.css";
import "./styles/native/shell.css";
import "./styles/native/controls.css";
import "./styles/native/pages.css";
import "./styles/native/chat.css";
import "./styles/reduced-motion.css";
import "./styles/hover-tips.css";
import { ThemeProvider } from "./theme/ThemeProvider";
import { ToastProvider } from "./components/common/Toast";
import { I18nProvider } from "./i18n";
import { installHoverTips } from "./lib/hoverTips";

installHoverTips();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <MotionConfig reducedMotion="user">
      <I18nProvider>
        <ThemeProvider>
          <ToastProvider>
            <App />
          </ToastProvider>
        </ThemeProvider>
      </I18nProvider>
    </MotionConfig>
  </StrictMode>,
);

// iOS Safari visualViewport fallback: keeps the Composer pinned above the virtual keyboard
// without pushing the chat header off-screen when interactive-widget=resizes-content is unsupported.
if (typeof window !== "undefined" && window.visualViewport) {
  const vv = window.visualViewport;
  const syncViewport = () => {
    const keyboardOpen = window.innerHeight - vv.height > 120;
    document.documentElement.style.setProperty("--vvh", keyboardOpen ? `${Math.round(vv.height)}px` : "");
    document.documentElement.dataset.kbOpen = keyboardOpen ? "1" : "0";
  };
  vv.addEventListener("resize", syncViewport);
  vv.addEventListener("scroll", syncViewport);
}

// Register minimal stream-safe Service Worker for PWA installability & static shell caching.
if (typeof navigator !== "undefined" && "serviceWorker" in navigator && import.meta.env.PROD) {
  window.addEventListener("load", () => {
    navigator.serviceWorker.register("/sw.js", { scope: "/" }).catch(() => undefined);
  });
}
