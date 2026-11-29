import { typographyRefs } from "../../theme/typographyScale";
const btn: React.CSSProperties = {
  width: 46,
  height: 32,
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
  border: "none",
  background: "transparent",
  color: "var(--text2)",
  cursor: "pointer",
  fontSize: typographyRefs.textLg,
  borderRadius: 4,
};
const btnHover = { background: "var(--surface3)" } as const;

export function WindowControls({
  max,
  onMinimize,
  onMaximize,
  onClose,
}: {
  max: boolean;
  onMinimize: () => void;
  onMaximize: () => void;
  onClose: () => void;
}) {
  return (
    <>
      <button
        type="button"
        title="最小化"
        style={btn}
        onMouseEnter={(e) => Object.assign(e.currentTarget.style, btnHover)}
        onMouseLeave={(e) => {
          e.currentTarget.style.background = "transparent";
        }}
        onClick={() => onMinimize()}
      >
        ─
      </button>
      <button
        type="button"
        title={max ? "还原" : "最大化"}
        style={btn}
        onMouseEnter={(e) => Object.assign(e.currentTarget.style, btnHover)}
        onMouseLeave={(e) => {
          e.currentTarget.style.background = "transparent";
        }}
        onClick={() => {
          onMaximize();
        }}
      >
        {max ? "❐" : "□"}
      </button>
      <button
        type="button"
        title="关闭"
        style={{ ...btn, color: "var(--text2)" }}
        onMouseEnter={(e) => {
          e.currentTarget.style.background = "rgba(220,38,38,0.25)";
          e.currentTarget.style.color = "var(--danger)";
        }}
        onMouseLeave={(e) => {
          e.currentTarget.style.background = "transparent";
          e.currentTarget.style.color = "var(--text2)";
        }}
        onClick={() => onClose()}
      >
        ×
      </button>
    </>
  );
}
