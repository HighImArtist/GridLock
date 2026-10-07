// "Jump to this tweak" hand-off from the command palette. The palette records
// the tweak id and navigates; the target panel opens on the tab that holds it
// (`pendingTweak`), and TweakRows scrolls the row into view, flashes it and
// focuses its switch (`takeFocus`). One-shot: the first consumer clears it.
let pending: string | null = null;

export function requestTweakFocus(tweakId: string): void {
  pending = tweakId;
}

/** Peek without consuming — panels use it to pick their initial tab. */
export function pendingTweak(): string | null {
  return pending;
}

/** Consume the request if `ids` contains it. */
export function takeFocus(ids: string[]): string | null {
  if (pending && ids.includes(pending)) {
    const id = pending;
    pending = null;
    return id;
  }
  return null;
}
