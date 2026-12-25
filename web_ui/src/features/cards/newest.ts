/// Wraps a loader that runs many times at once (every board event reloads):
/// `apply` gets an answer only when no later request was answered before it,
/// so a slow old answer never replaces a newer one.
export function newest_only<T>(apply: (value: T) => void): (load: Promise<T>) => Promise<void> {
  let asked = 0;
  let shown = 0;
  return async (load) => {
    asked += 1;
    const turn = asked;
    const value = await load;
    if (turn < shown) return;
    shown = turn;
    apply(value);
  };
}
