import { createContext, useContext, useInsertionEffect, useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { getWindowLayerStack, type WindowLayerEntry } from "./windowLayerStack";
import "./windowLayer.css";

const LayerOwner = createContext<React.RefObject<WindowLayerEntry | null> | null>(null);

export { reserveWindowLayerOpen } from "./windowLayerStack";

export function WindowLayer({
  children,
  active = true,
  modal = false,
  onEscape,
  onCommandKey,
  openOrder,
  activateOrder,
  ownerDocument,
}: {
  children: ReactNode;
  active?: boolean;
  modal?: boolean;
  onEscape?: () => void;
  onCommandKey?: (event: KeyboardEvent) => void;
  openOrder?: number;
  activateOrder?: number;
  ownerDocument?: Document;
}) {
  const parent = useContext(LayerOwner);
  const layerDocument = ownerDocument ?? (typeof document === "undefined" ? undefined : document);
  const stack = layerDocument ? getWindowLayerStack(layerDocument) : null;
  const entry = useRef<WindowLayerEntry | null>(null);
  const appliedActivation = useRef<number | undefined>(undefined);
  const node = useRef<HTMLDivElement>(null);
  const options = { active, modal, onEscape, onCommandKey };


  useInsertionEffect(() => {
    if (!stack) return;
    stack.retain();
    return () => stack.release();
  }, [stack]);

  useLayoutEffect(() => {
    if (!stack || !node.current) return;
    const registration: WindowLayerEntry = {
      node: node.current,
      owner: parent,
      options,
      returnFocus: null,
      order: 0,
    };
    entry.current = registration;
    stack.register(registration, openOrder);
    return () => {
      entry.current = null;
      stack.unregister(registration);
    };
  }, [stack]);

  useLayoutEffect(() => {
    if (!stack || !entry.current) return;
    stack.update(entry.current, options, openOrder);
    if (appliedActivation.current !== activateOrder) {
      appliedActivation.current = activateOrder;
      stack.activate(entry.current, activateOrder);
    }
  });

  if (!stack) return null;
  return createPortal(
    <LayerOwner.Provider value={entry}>
      <div ref={node} data-window-layer="" tabIndex={-1}>{children}</div>
    </LayerOwner.Provider>,
    stack.host,
  );
}

/** Visual-only portals follow their owning window layer without becoming a dismissible layer. */
export function WindowLayerDecoration({ children }: { children: ReactNode }) {
  const owner = useContext(LayerOwner);
  if (typeof document === "undefined") return null;
  return createPortal(children, owner?.current?.node ?? document.body);
}
