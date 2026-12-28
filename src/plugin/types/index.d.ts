// skein's $.state contract: every value the hooks module keeps for a session, by key.
//
// One place for the types. A feature file imports its types from here, never declares its own,
// and adds its key below when it first keeps a value. Self-contained on purpose: no import and no
// reference, as the engine asks of a contract.
//
// A value outlives a hot reload, so code meets what an older version of itself stored. Change a
// value's fields and its `atom` takes a new `shape` tag in the same commit.

/** What `/skein` answers with: who this session is, read once when it starts. */
export type SkeinIdentity = {
  /** The box's name from `$SKEIN_BOX`, or null when the session is not in a skein box. */
  box: string | null
  /** The plugin's own version, from its `.claude-plugin/plugin.json`. */
  version: string
}

/** One tracker item this session claimed and has not yet completed or released, as skein saw it. */
export type SkeinLease = {
  /** The tracker's id for the item, as `claim` took it. */
  workItemId: string
  /** The item's short name (`SKEIN-1364`), from the claim's briefing; null when not seen. */
  readableId: string | null
  /** The item's title, from the claim's briefing; null when not seen. */
  title: string | null
  /** The subagent whose call claimed it, or null for the main conversation or unknown. */
  agentId: string | null
  /** When the tracker last said the lease runs out, in ms since the epoch; null when not said. */
  expiresAt: number | null
  /** How long one renewal keeps the lease, in ms, from the tracker's own answer; null when not said. */
  renewsForMs: number | null
  /** The main-conversation turn count at the last call that named this item. */
  touchedTurn: number
  /** True once the box was reminded that this item went quiet: it is reminded once per item (SKEIN-1616). */
  remindedIdle: boolean
  /** True when the tracker labels the item needs-human: it waits on a person, and is never a quiet claim. */
  needsHuman: boolean
  /** The expiry the box was last warned about, or null. */
  remindedExpiryAt: number | null
}

/** What this session holds in the tracker, kept from the tracker tools' own answers (SKEIN-1366). */
export type SkeinLeases = {
  /** The leases held now, oldest claim first. */
  items: SkeinLease[]
  /** Main-conversation turns completed so far in this session. */
  turns: number
  /** True once any tracker tool answered in this session: there is a tracker to ask. */
  hasTracker: boolean
}

/** skein's box guide as the system prompt carries it (SKEIN-1365, SKEIN-1615). */
export type SkeinGuide = {
  /** The text added to the prompt's environment section; empty when there is none to add. */
  section: string
}

/**
 * What the attention feature last wrote for the cockpit (`hooks/attention.ts`): the moment the box
 * needs its person, as the engine saw it. `waiting` from the session's start, when no turn has run
 * yet and the person is at the prompt; an older build wrote `loaded` there, which the cockpit still
 * reads as `waiting`.
 */
export type SkeinAttentionState =
  | 'working'
  | 'compacting'
  | 'permission'
  | 'question'
  | 'waiting'
  | 'interrupted'
  | 'refused'
  | 'error'
  | 'ended'

/** The highest rate-limit mark a window has crossed, as it was when it crossed. */
export type SkeinAttentionLimit = {
  /** The window: `five_hour`, `seven_day`, or a gateway's `spend_limit`. */
  kind: string
  /** The mark crossed, one of the feature's `LIMIT_MARKS`. */
  mark: number
  percentUsed: number
  /** When the window resets, ISO 8601, or empty when the engine did not say. */
  resetsAt: string
}

/** The attention feature's session: where it writes, and what it last wrote. */
/**
 * Which heartbeat a signal file is beating on (`hooks/attention.ts`, SKEIN-1677). Not held in the
 * session's state: it is the environment's, and a reload starting it over is what it is there to show.
 */
export type SkeinAttentionHeart = {
  /** When this heartbeat was started, ISO 8601. */
  since: string
  /** The event that started it: `session.start`, or the one that found it missing. */
  by: string
  /** Empty for a session's start; `unarmed` when there was none, `silent` when one had stopped. */
  why: '' | 'unarmed' | 'silent'
  /** How many this environment has started. */
  arms: number
}

export type SkeinAttention = {
  /** `<fleet root>/.skein/reports/<box>/mod.json`, from `probe/box-self.sh` (SKEIN-1896). */
  file: string
  box: string
  /** The plugin's own version, so the cockpit can say which mod wrote it. */
  version: string
  session: string
  state: SkeinAttentionState
  /** When `state` was entered, ISO 8601; empty only between a change and its stamp. */
  at: string
  /** The tool asked about, or the session's end reason; empty otherwise. */
  detail: string
  /** The last turn's `reason` (`answer`, `aborted`, `refusal`, `error`), or empty. */
  stop: string
  /**
   * The first line of the prompt that started the main loop's last turn, cut to one line of a
   * row; empty before the first. Absent only in what a session held before the field existed.
   */
  prompt?: string
  /** The tool call a person is being asked about, so its return is seen to settle it. */
  asking: string
  /**
   * The last call `tool.check` put to a person, not yet shown to them: a mode's classifier may still
   * settle it. The permission dialog's notification names no call, so this names it.
   */
  asked: { id: string; tool: string } | null
  /** The last mark crossed, kept until a higher one. */
  limit: SkeinAttentionLimit | null
  /** The highest mark each window has reached, by window kind. */
  marks: Record<string, number>
  /**
   * What the engine held in the background, other than agents, when the main loop last stopped:
   * shells it runs in the background and monitors. skein restarts an idle box onto a new version
   * with these running, and tells the resumed agent which they were (SKEIN-1654).
   */
  watchers: SkeinWatcher[]
  /** Workflows in flight when the main loop last stopped: work, counted with the agents. */
  workflows: number
  /** The messages a used-up limit holds from this box, or null. Absent only in what a session held
   * before the field existed. */
  mail?: SkeinHeldMail | null
}

/**
 * The messages waiting for this box while a used-up usage limit holds them (`hooks/wake.ts`,
 * SKEIN-2191): how many and whose, never what they say.
 */
export type SkeinHeldMail = {
  /** When that limit resets, ISO 8601, or empty when the engine did not say. */
  until: string
  /** When the owner's own are taken if that is before `until`, ISO 8601, else empty. */
  tried: string
  /** How many the owner wrote or answered. */
  yours: number
  /** How many are skein's own. */
  skein: number
  /** How many each other box sent, by the name it gave itself; the most `HELD_BOXES`. */
  boxes: { name: string; n: number }[]
  /** How many more came from boxes past those. */
  others: number
}

/** One thing the engine ran in the background: its kind (`shell`, `monitor`) and what it is. */
export type SkeinWatcher = { kind: string; what: string }

/** What the one line above the prompt says: how many things wait on the person, and in what few
 * words, the loudest first (`hooks/band.tsx`). */
export type SkeinBand = { count: number; what: string[] }

/** When this session was last given skein's list of what the box can remove at a Stop
 * (`hooks/housekeeping.ts`), in ms since the epoch, and whether a Stop has found the list gone
 * since, so that its return is a new crossing. */
export type SkeinHousekeeping = { at: number; gone: boolean }

declare module 'claude-code' {
  interface PluginState {
    skein: {
      identity: Shaped<SkeinIdentity | null>
      leases: Shaped<SkeinLeases | null>
      /** True once this session asked the tracker's `held` itself (SKEIN-1400). */
      leasesSeeded: boolean
      guide: Shaped<SkeinGuide | null>
      attention: Shaped<SkeinAttention | null>
      band: Shaped<SkeinBand | null>
      housekeeping: Shaped<SkeinHousekeeping | null>
    }
  }
}
