import { nextTick, useTemplateRef, watch } from "vue";

// Vue keeps leaving dialogs mounted during their animation.
export function deactivateModal(element: Element) {
  element.setAttribute("inert", "");
}

// The main window is inert while teleported dialogs are open.
export function useModalFocus(open: () => boolean) {
  const panel = useTemplateRef<HTMLElement>("panel");
  let previous: HTMLElement | null = null;
  watch(open, async (active) => {
    if (active) previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    await nextTick();
    if (active !== open()) return;
    if (active) panel.value?.focus();
    else if (previous?.isConnected) previous.focus({ preventScroll: true });
  }, { flush: "sync" });

  function trapFocus(event: KeyboardEvent) {
    const root = panel.value;
    if (!root || event.key !== "Tab") return;
    const controls = Array.from(root.querySelectorAll<HTMLElement>(
      'button:enabled, input:enabled, summary, video[controls], [tabindex="0"]',
    )).filter((child) => child.getClientRects().length);
    const current = document.activeElement;
    const first = controls[0], last = controls[controls.length - 1];
    if (current === root || !first || (event.shiftKey ? current === first : current === last)) {
      event.preventDefault();
      ((event.shiftKey ? last : first) ?? root).focus();
    }
  }
  return { panel, trapFocus };
}
