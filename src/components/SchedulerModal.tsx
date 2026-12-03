import { Bell, Clock, Play, Power, Trash2, X } from "lucide-react";
import type { PostQueueAction, ScheduleConfig } from "../types/download";

const POWER_ACTIONS: Array<{ value: PostQueueAction; label: string }> = [
  { value: "none", label: "Do Nothing" },
  { value: "quit", label: "Quit App" },
  { value: "sleep", label: "Sleep" },
  { value: "shutdown", label: "Shut Down" },
];

interface SchedulerModalProps {
  schedule: ScheduleConfig;
  onChangeSchedule: (next: ScheduleConfig) => void;
  notifyEnabled: boolean;
  onToggleNotify: (checked: boolean) => void;
  onRunDeferredNow: () => void;
  onClose: () => void;
}

function computeNextTriggerText(timeStr: string): string {
  const [hStr, mStr] = timeStr.split(":");
  const h = Number(hStr);
  const m = Number(mStr);
  if (!Number.isFinite(h) || !Number.isFinite(m)) return "";

  const now = new Date();
  const target = new Date(now);
  target.setHours(h, m, 0, 0);
  if (target.getTime() <= now.getTime()) {
    target.setDate(target.getDate() + 1);
  }
  const diffMins = Math.round((target.getTime() - now.getTime()) / 60_000);
  const hrs = Math.floor(diffMins / 60);
  const mins = diffMins % 60;
  if (hrs > 0) return `in ${hrs}h ${mins}m`;
  return `in ${Math.max(1, mins)}m`;
}

export function SchedulerModal({
  schedule,
  onChangeSchedule,
  notifyEnabled,
  onToggleNotify,
  onRunDeferredNow,
  onClose,
}: SchedulerModalProps) {
  function removeDeferred(urlToRemove: string) {
    onChangeSchedule({
      ...schedule,
      deferredUrls: schedule.deferredUrls.filter((u) => u !== urlToRemove),
    });
  }

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <section
        className="modal-panel scheduler-modal"
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-label="Download scheduler"
      >
        <div className="modal-top">
          <div>
            <h2 className="modal-title">Scheduler &amp; Alerts</h2>
            <p className="modal-subtitle">
              Automate overnight downloads and get notified when transfers finish.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            aria-label="Close scheduler"
          >
            <X size={16} />
          </button>
        </div>

        <div className="settings-body">
          <div className="setting-group">
            <label className="switch-row">
              <div>
                <div className="setting-label">Enable Download Schedule</div>
                <div className="setting-hint">
                  {schedule.enabled
                    ? `Next start at ${schedule.startTime} (${computeNextTriggerText(schedule.startTime)})`
                    : "Automatically start deferred URLs & resume paused transfers"}
                </div>
              </div>
              <input
                type="checkbox"
                className="toggle-input"
                checked={schedule.enabled}
                onChange={(e) =>
                  onChangeSchedule({ ...schedule, enabled: e.target.checked })
                }
              />
            </label>
          </div>

          <div className="schedule-time-grid">
            <div className="setting-group">
              <label className="setting-label" htmlFor="sched-start-time">
                Start Queue At
              </label>
              <div className="time-input-wrap">
                <Clock size={14} className="dir-icon" />
                <input
                  id="sched-start-time"
                  type="time"
                  className="text-input"
                  value={schedule.startTime}
                  onChange={(e) =>
                    onChangeSchedule({ ...schedule, startTime: e.target.value })
                  }
                />
              </div>
            </div>

            <div className="setting-group">
              <label className="setting-label" htmlFor="sched-stop-time">
                <input
                  type="checkbox"
                  checked={schedule.stopEnabled}
                  onChange={(e) =>
                    onChangeSchedule({ ...schedule, stopEnabled: e.target.checked })
                  }
                  style={{ marginRight: 6 }}
                />
                Pause All At
              </label>
              <div className="time-input-wrap">
                <Clock size={14} className="dir-icon" />
                <input
                  id="sched-stop-time"
                  type="time"
                  className="text-input"
                  disabled={!schedule.stopEnabled}
                  value={schedule.stopTime}
                  onChange={(e) =>
                    onChangeSchedule({ ...schedule, stopTime: e.target.value })
                  }
                />
              </div>
            </div>
          </div>

          <div className="setting-group">
            <div className="setting-label-row">
              <span className="setting-label">
                Deferred Schedule Queue ({schedule.deferredUrls.length})
              </span>
              {schedule.deferredUrls.length > 0 && (
                <div className="checksum-actions">
                  <button
                    type="button"
                    className="btn-subtle"
                    onClick={onRunDeferredNow}
                  >
                    <Play size={11} />
                    Run Now
                  </button>
                  <button
                    type="button"
                    className="btn-subtle"
                    onClick={() =>
                      onChangeSchedule({ ...schedule, deferredUrls: [] })
                    }
                  >
                    <Trash2 size={11} />
                    Clear
                  </button>
                </div>
              )}
            </div>
            {schedule.deferredUrls.length === 0 ? (
              <div className="setting-hint">
                No URLs waiting. Use <strong>Batch Import → Schedule</strong> to defer links for
                the next scheduled window.
              </div>
            ) : (
              <div className="deferred-list">
                {schedule.deferredUrls.map((u) => (
                  <div key={u} className="deferred-row">
                    <span className="deferred-url" title={u}>
                      {u}
                    </span>
                    <button
                      type="button"
                      className="row-btn"
                      onClick={() => removeDeferred(u)}
                      title="Remove from scheduled queue"
                    >
                      <X size={13} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>

          <div className="setting-group">
            <div className="setting-label-row">
              <span className="setting-label" style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                <Power size={13} />
                When All Transfers Finish
              </span>
              <span className="setting-hint">15s cancelable countdown</span>
            </div>
            <div className="pill-selector">
              {POWER_ACTIONS.map((opt) => {
                const active = (schedule.postQueueAction ?? "none") === opt.value;
                return (
                  <button
                    key={opt.value}
                    type="button"
                    className={`pill-opt ${active ? "pill-opt-active" : ""}`}
                    onClick={() =>
                      onChangeSchedule({ ...schedule, postQueueAction: opt.value })
                    }
                  >
                    {opt.label}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="setting-group">
            <label className="switch-row">
              <div className="sub-toggle-info">
                <Bell size={15} />
                <div>
                  <div className="setting-label">Completion Chime &amp; Notification</div>
                  <div className="setting-hint">
                    Plays a subtle sound and shows a toast when downloads finish
                  </div>
                </div>
              </div>
              <input
                type="checkbox"
                className="toggle-input"
                checked={notifyEnabled}
                onChange={(e) => onToggleNotify(e.target.checked)}
              />
            </label>
          </div>
        </div>

        <div className="modal-footer">
          <button type="button" className="btn-primary" onClick={onClose}>
            Done
          </button>
        </div>
      </section>
    </div>
  );
}
