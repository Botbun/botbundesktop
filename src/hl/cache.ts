import { invoke } from "../invoke";

// Screen-side cache for the two lists every Hyperliquid page reads.
//
// A page opened again shows the last answer at once and refreshes it in the
// background, and pages asking at the same moment (the header strip, Mission
// control, Positions, Agents) share one request instead of sending one each.
// The commands themselves are unchanged; this only decides when to ask.

type Slot<T> = { value: T | null; inflight: Promise<T> | null };

const agentsSlot: Slot<unknown[]> = { value: null, inflight: null };
const fillsSlot: Slot<unknown[]> = { value: null, inflight: null };

function load<T>(slot: Slot<unknown[]>, ask: () => Promise<T[]>): Promise<T[]> {
  if (slot.inflight) return slot.inflight as Promise<T[]>;
  const p = ask()
    .then((v) => {
      slot.value = v;
      return v;
    })
    .finally(() => {
      slot.inflight = null;
    });
  slot.inflight = p as Promise<unknown[]>;
  return p;
}

/// The last agent list this window received, or null before the first answer.
export const cachedAgents = <T>(): T[] | null => agentsSlot.value as T[] | null;
/// `hl_list_agents`, shared by every caller asking at the same time.
export const loadAgents = <T>(): Promise<T[]> => load<T>(agentsSlot, () => invoke<T[]>("hl_list_agents"));

/// The last fills list (`hl_fills`, all agents, 5000 rows), or null.
export const cachedFills = <T>(): T[] | null => fillsSlot.value as T[] | null;
export const loadFills = <T>(): Promise<T[]> => load<T>(fillsSlot, () => invoke<T[]>("hl_fills", { agentId: null, limit: 5000 }));
