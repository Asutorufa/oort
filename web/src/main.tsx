import { MotionConfig } from "motion/react";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./theme/tokens.css";
import "./index.css";
import "./styles/fork-search.css";
import "./styles/files-mentions.css";
import "./styles/streaming-tools.css";
import "./styles/attachments.css";
import "./styles/responsive-settings.css";
import "./styles/workspace-obs.css";
import "./styles/command-palette.css";
import "./styles/quoting.css";
import "./styles/context-breakdown.css";
import "./styles/widgets-reusable.css";
import "./styles/widgets-intelligent.css";
import "./styles/session-actions.css";
import "./styles/approval-rules.css";
import "./styles/canvas.css";
import "./styles/citations.css";
import "./styles/responsive-mobile.css";
import { ThemeProvider } from "./theme/ThemeProvider";
import { ToastProvider } from "./components/common/Toast";
import { I18nProvider } from "./i18n";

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
