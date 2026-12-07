import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Btn } from "./uiChrome";
import type { BigBearThinkingCapability } from "./types";

const EFFORT_LABELS: Record<string, string> = {
  low: "低",
  medium: "中",
  high: "高",
  xhigh: "很高",
  max: "最大",
};

function ThinkingIcon({ size = 16 }: { size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor"
      strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M9 18h6m-5 4h4m-5-7c0-1-3-2.5-3-6a6 6 0 1 1 12 0c0 3.5-3 5-3 6v1H9z" />
    </svg>
  );
}

function ChevronIcon() {
  return (
    <svg width={10} height={10} viewBox="0 0 24 24" fill="none" stroke="currentColor"
      strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="m6 9 6 6 6-6" />
    </svg>
  );
}

export type ThinkingChoiceValue = {
  enableThinking: boolean | "";
  thinkingEffort: string;
};

type Props = {
  capability: BigBearThinkingCapability;
  enableThinking: boolean | "" | null | undefined;
  thinkingEffort: string | null | undefined;
  disabled?: boolean;
  modelLabel?: string;
  onChange: (next: ThinkingChoiceValue) => void;
};

type Choice = { id: string; label: string };

function effortLabel(level: string): string {
  return EFFORT_LABELS[level] ?? level;
}

/** Compact thinking control aligned with BigBear TextThinkingChoice: 28px trigger + menu (off / on / effort). */
export function ThinkingChoice({
  capability,
  enableThinking,
  thinkingEffort,
  disabled = false,
  modelLabel = "文本模型",
  onChange,
}: Props) {
  const levels = capability.effort?.levels ?? [];
  const hasSwitch = capability.supported === true;
  const visible = hasSwitch || levels.length > 0;
  const [menu, setMenu] = useState<{ x: number; y: number }>();
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const resolvedEnabled =
    enableThinking === "" || enableThinking === undefined || enableThinking === null
      ? null
      : enableThinking;
  // Match client: unset + null defaultEnabled => inactive/off for display.
  const active = resolvedEnabled ?? capability.defaultEnabled ?? false;
  const effort = levels.find(level => level === (thinkingEffort ?? ""));
  const selected = hasSwitch && !active
    ? "off"
    : effort
      ? `effort:${effort}`
      : levels.length
        ? "default"
        : "on";

  const choices: Choice[] = [
    ...(hasSwitch ? [{ id: "off", label: "关闭" }] : []),
    ...(levels.length === 0 ? [{ id: "on", label: "开启" }] : []),
    ...(levels.length > 0 ? [{ id: "default", label: "默认" }] : []),
    ...levels.map(level => ({ id: `effort:${level}`, label: effortLabel(level) })),
  ];
  const currentLabel = choices.find(choice => choice.id === selected)?.label ?? "默认";
  const displayLabel = selected === "default" && hasSwitch ? "开启" : currentLabel;
  // Intensity lives in the dropdown whenever the catalog exposes levels.
  const showDepth = levels.length > 0 && (!hasSwitch || active);
  const ariaLabel = `${modelLabel} · 思考模式`;

  useEffect(() => {
    if (!menu) return;
    const onDoc = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (menuRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      setMenu(undefined);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setMenu(undefined);
        triggerRef.current?.focus();
      }
    };
    document.addEventListener("mousedown", onDoc);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey);
    };
  }, [menu]);

  useLayoutEffect(() => {
    if (menu) menuRef.current?.querySelector<HTMLButtonElement>('[aria-checked="true"]')?.focus();
  }, [menu]);

  if (!visible) return null;

  const apply = (choiceId: string) => {
    if (choiceId === "off") {
      onChange({ enableThinking: false, thinkingEffort: thinkingEffort ?? "" });
    } else if (choiceId === "on") {
      onChange({ enableThinking: true, thinkingEffort: thinkingEffort ?? "" });
    } else if (choiceId === "default") {
      onChange({
        enableThinking: hasSwitch ? true : "",
        thinkingEffort: "",
      });
    } else if (choiceId.startsWith("effort:")) {
      onChange({
        enableThinking: hasSwitch ? true : "",
        thinkingEffort: choiceId.slice("effort:".length),
      });
    }
    setMenu(undefined);
    triggerRef.current?.focus();
  };

  const openMenu = (button: HTMLButtonElement) => {
    const rect = button.getBoundingClientRect();
    setMenu({ x: Math.max(8, rect.right - 112), y: rect.bottom + 4 });
  };

  return (
    <span className="thinking-choice">
      <Btn
        ref={triggerRef}
        type="button"
        variant={selected === "off" ? "ghost" : showDepth ? "secondary" : "primary"}
        size="compact"
        disabled={disabled}
        style={{
          padding: showDepth ? "0 6px" : "0 5px",
          height: 28,
          minHeight: 28,
          boxSizing: "border-box",
          ...(showDepth ? {} : { border: "1px solid transparent" }),
          boxShadow: "none",
        }}
        aria-label={ariaLabel}
        aria-expanded={!!menu}
        aria-haspopup="menu"
        title={`${ariaLabel} · ${currentLabel}`}
        onClick={event => {
          if (menu) {
            setMenu(undefined);
            return;
          }
          openMenu(event.currentTarget);
        }}
      >
        {showDepth ? (
          <span className="thinking-choice__value">
            {[...new Set([displayLabel, ...choices.filter(c => c.id.startsWith("effort:")).map(c => c.label)])].map(label => (
              <span key={label} className="thinking-choice__label-size" data-label={label} aria-hidden="true" />
            ))}
            <span>{displayLabel}</span>
          </span>
        ) : (
          <ThinkingIcon size={16} />
        )}
        <ChevronIcon />
      </Btn>
      {menu ? (
        <div
          ref={menuRef}
          className="thinking-choice__menu"
          role="menu"
          style={{ left: menu.x, top: menu.y }}
          onKeyDown={event => {
            if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
            event.preventDefault();
            const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]'));
            const index = buttons.indexOf(event.target as HTMLButtonElement);
            buttons[(index + (event.key === "ArrowDown" ? 1 : buttons.length - 1)) % buttons.length]?.focus();
          }}
        >
          {choices.map(choice => (
            <button
              key={choice.id}
              type="button"
              role="menuitemradio"
              aria-checked={choice.id === selected}
              className="thinking-choice__item"
              data-checked={choice.id === selected || undefined}
              onClick={() => apply(choice.id)}
            >
              <span className="thinking-choice__check" aria-hidden="true">
                {choice.id === selected ? "✓" : ""}
              </span>
              <span>{choice.label}</span>
            </button>
          ))}
        </div>
      ) : null}
    </span>
  );
}
