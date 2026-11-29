import { useEffect, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { WindowControls } from "../../../ui/src/components/common/WindowControls";
import "../../../ui/src/components/common/window-title-bar.css";

export default function PromptWindowTitleBar() {
  const [max, setMax] = useState(false);
  const window = isTauri() ? getCurrentWindow() : null;
  const label = window?.label;

  useEffect(() => {
    if (!label) return;
    const current = getCurrentWindow();
    let active = true;
    const refresh = () => {
      void current.isMaximized().then(value => {
        if (active) setMax(value);
      }).catch(console.error);
    };
    const unlisten = current.onResized(refresh);
    void unlisten.then(refresh).catch(console.error);
    return () => {
      active = false;
      void unlisten.then(dispose => dispose()).catch(console.error);
    };
  }, [label]);

  if (!window) return null;

  return (
    <header data-ui-panel="primary" className="window-title-bar">
      <div data-tauri-drag-region className="window-title-bar__identity">
        <span data-tauri-drag-region aria-hidden className="window-title-bar__brand">B</span>
        <span data-tauri-drag-region className="window-title-bar__title">提示词优化</span>
      </div>
      <div data-tauri-drag-region className="window-title-bar__drag-space" />
      <div className="window-title-bar__controls">
        <WindowControls max={max}
          onMinimize={() => void window.minimize().catch(console.error)}
          onMaximize={() => void window.toggleMaximize().catch(console.error)}
          onClose={() => void window.close().catch(console.error)} />
      </div>
    </header>
  );
}
