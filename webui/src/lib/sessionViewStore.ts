/**
 * Per-session mirror of the daemon's Session View Authority.
 *
 * The authority in the runtime-owner process is the single source of truth for
 * todos / tasks / steer queue / activity. This store only keeps the latest
 * revisioned snapshot per session so:
 * - switching sessions can paint synchronously from cache (render-first), then
 *   reconcile in the background;
 * - stale snapshots/deltas (older boot_id or revision) are rejected;
 * - daemon restarts (new boot_id) reset local revision watermarks.
 */

export interface SessionViewSection<T> {
  revision: number;
  value: T;
}

export interface ActivityView {
  running: boolean;
  status: string;
  started_at?: number | null;
  updated_at?: number;
}

export interface TodoViewItem {
  id?: string | null;
  content: string;
  status: 'pending' | 'in_progress' | 'completed' | string;
}

export interface TodosView {
  items: TodoViewItem[];
  revision: number;
}

export interface TaskViewRow {
  task_id: string;
  kind: string;
  pid: number;
  command: string;
  uptime_secs: number;
  log_path: string;
  hard_limit_secs: number;
  started_at_ms: number;
  pty?: boolean;
  input_owner?: 'agent' | 'user';
}

export interface TasksView {
  items: TaskViewRow[];
  configured_max_timeout_secs: number;
  next_pulse_at_ms?: number | null;
  pulse_interval_secs?: number | null;
}

export interface PendingSteerItem {
  client_input_id?: string | null;
  message_id?: string | null;
  text: string;
  display_text?: string | null;
  status: string;
  created_at: number;
}

export interface SteersView {
  queue: Array<Record<string, unknown>>;
  queue_revision: number;
  pending: PendingSteerItem[];
}

export interface SessionConfigView {
  provider: string;
  model: string;
  reasoning_effort?: string | null;
  thinking_budget?: number | null;
  approval_mode: string;
  global_mode: boolean;
}

export interface InteractiveItemView {
  kind: string;
  request_id: string;
  payload: Record<string, unknown>;
}

export interface InteractiveView {
  pending: InteractiveItemView[];
}

export type SessionViewSectionName =
  | 'activity'
  | 'todos'
  | 'tasks'
  | 'steers'
  | 'config'
  | 'interactive'
  | 'usage';

export interface SessionViewSnapshot {
  type?: 'view_snapshot';
  session_id: string;
  boot_id: string;
  rev: number;
  activity: SessionViewSection<ActivityView>;
  todos: SessionViewSection<TodosView>;
  tasks: SessionViewSection<TasksView>;
  steers: SessionViewSection<SteersView>;
  config: SessionViewSection<SessionConfigView>;
  interactive: SessionViewSection<InteractiveView>;
  usage: SessionViewSection<unknown>;
}

export interface SessionViewDelta {
  type?: 'view_delta';
  session_id: string;
  boot_id: string;
  rev: number;
  section: SessionViewSectionName;
  section_revision: number;
  value: unknown;
}

export interface ApplyResult {
  accepted: boolean;
  /** True when a new snapshot belongs to a different daemon boot epoch. */
  epochChanged: boolean;
  /** True when a delta jumped over one or more revisions (caller should resync). */
  gap: boolean;
}

function emptySection<T>(value: T): SessionViewSection<T> {
  return { revision: 0, value };
}

export class SessionViewStore {
  private docs = new Map<string, SessionViewSnapshot>();
  private listeners = new Map<string, Set<() => void>>();
  private maxSessions: number;

  constructor(maxSessions = 32) {
    this.maxSessions = Math.max(1, maxSessions);
  }

  get(sessionId: string | null | undefined): SessionViewSnapshot | null {
    if (!sessionId) return null;
    return this.docs.get(sessionId) ?? null;
  }

  /** Boot id currently cached for a session (used to reset revision stamps). */
  bootIdFor(sessionId: string | null | undefined): string | null {
    if (!sessionId) return null;
    return this.docs.get(sessionId)?.boot_id ?? null;
  }

  applySnapshot(snapshot: SessionViewSnapshot | null | undefined): ApplyResult {
    if (!snapshot || !snapshot.session_id || !snapshot.boot_id) {
      return { accepted: false, epochChanged: false, gap: false };
    }
    const sid = snapshot.session_id;
    const prev = this.docs.get(sid);
    if (prev && prev.boot_id === snapshot.boot_id && snapshot.rev <= prev.rev) {
      return { accepted: false, epochChanged: false, gap: false };
    }
    const epochChanged = !!prev && prev.boot_id !== snapshot.boot_id;
    // Normalize missing sections defensively (older/hand-written frames).
    const normalized: SessionViewSnapshot = {
      ...snapshot,
      activity: snapshot.activity ?? emptySection({ running: false, status: 'idle', updated_at: 0 }),
      todos: snapshot.todos ?? emptySection({ items: [], revision: 0 }),
      tasks: snapshot.tasks ?? emptySection({
        items: [],
        configured_max_timeout_secs: 0,
        next_pulse_at_ms: null,
        pulse_interval_secs: null,
      }),
      steers: snapshot.steers ?? emptySection({ queue: [], queue_revision: 0, pending: [] }),
      config: snapshot.config ?? emptySection({
        provider: '',
        model: '',
        reasoning_effort: null,
        thinking_budget: null,
        approval_mode: '',
        global_mode: false,
      }),
      interactive: snapshot.interactive ?? emptySection({ pending: [] }),
      usage: snapshot.usage ?? emptySection(null),
    };
    // Refresh LRU position.
    this.docs.delete(sid);
    this.docs.set(sid, normalized);
    while (this.docs.size > this.maxSessions) {
      const oldest = this.docs.keys().next().value;
      if (oldest === undefined) break;
      this.docs.delete(oldest);
    }
    this.emit(sid);
    return { accepted: true, epochChanged, gap: false };
  }

  applyDelta(delta: SessionViewDelta | null | undefined): ApplyResult {
    if (!delta || !delta.session_id || !delta.boot_id) {
      return { accepted: false, epochChanged: false, gap: false };
    }
    const sid = delta.session_id;
    const prev = this.docs.get(sid);
    if (!prev || prev.boot_id !== delta.boot_id) {
      // A delta for a different boot epoch cannot be applied; the caller
      // should reconnect to obtain a fresh snapshot.
      return { accepted: false, epochChanged: false, gap: true };
    }
    if (delta.rev <= prev.rev) {
      return { accepted: false, epochChanged: false, gap: false };
    }
    const gap = delta.rev > prev.rev + 1;
    const next: SessionViewSnapshot = {
      ...prev,
      rev: delta.rev,
      [delta.section]: {
        revision: delta.section_revision,
        value: delta.value,
      },
    } as SessionViewSnapshot;
    this.docs.delete(sid);
    this.docs.set(sid, next);
    this.emit(sid);
    return { accepted: true, epochChanged: false, gap };
  }

  subscribe(sessionId: string, listener: () => void): () => void {
    let set = this.listeners.get(sessionId);
    if (!set) {
      set = new Set();
      this.listeners.set(sessionId, set);
    }
    set.add(listener);
    return () => {
      const current = this.listeners.get(sessionId);
      if (!current) return;
      current.delete(listener);
      if (current.size === 0) this.listeners.delete(sessionId);
    };
  }

  clear(): void {
    this.docs.clear();
    this.listeners.clear();
  }

  private emit(sessionId: string): void {
    const set = this.listeners.get(sessionId);
    if (!set) return;
    for (const listener of [...set]) {
      try {
        listener();
      } catch {
        /* listener errors must not break delivery */
      }
    }
  }
}

export const sessionViewStore = new SessionViewStore();
