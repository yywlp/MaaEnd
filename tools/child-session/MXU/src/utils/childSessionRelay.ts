import { Channel, invoke } from '@tauri-apps/api/core';
import type { LogType } from '@/stores/types';
import { redactLogText } from '@/utils/logSecrets';
import type { TFunction } from 'i18next';

type RunResult = 'startFailed' | 'failed' | 'succeeded' | 'stopped';
type ReportEvent =
  | { kind: 'log'; level: LogType; message: string }
  | { kind: 'finished'; result: RunResult; detail?: string };
type HostEvent =
  | ReportEvent
  | { kind: 'launched' }
  | { kind: 'interrupted' }
  | { kind: 'monitorFailed'; detail: string };

let reportedInstanceId: string | undefined;
let pendingWrite = Promise.resolve();
let reportFinished = false;

export function setChildSessionLogInstance(instanceId: string) {
  reportedInstanceId = instanceId;
}

function appendReport(event: ReportEvent) {
  const write = pendingWrite.then(() => invoke<void>('write_child_session_event', { event }));
  pendingWrite = write.catch((err) => console.error('Desktop Session report write failed:', err));
  return write;
}

export function relayChildSessionLog(instanceId: string, level: LogType, message: string) {
  if (instanceId === reportedInstanceId && !reportFinished) {
    void appendReport({ kind: 'log', level, message: redactLogText(message) });
  }
}

export async function finishChildSessionReport(result: RunResult, detail?: string) {
  if (reportFinished) return;
  reportFinished = true;
  await appendReport({ kind: 'finished', result, detail: detail && redactLogText(detail) });
}

const logTypes: readonly LogType[] = ['info', 'success', 'warning', 'error', 'agent', 'focus'];

export async function startChildSession(
  instanceId: string,
  config: unknown,
  t: TFunction,
  addLog: (log: { type: LogType; message: string }) => void,
) {
  const onEvent = new Channel<HostEvent>((event) => {
    if (event.kind === 'launched') {
      addLog({ type: 'info', message: t('settings.childSessionStarted') });
      return;
    }

    let type: LogType;
    let message: string;
    switch (event.kind) {
      case 'log':
        type = logTypes.includes(event.level) ? event.level : 'info';
        message = event.message;
        break;
      case 'finished':
        type =
          event.result === 'succeeded'
            ? 'success'
            : event.result === 'stopped'
              ? 'warning'
              : 'error';
        message = t(`settings.childSessionResult.${event.result}`);
        if (event.detail) message += ` ${event.detail}`;
        break;
      case 'interrupted':
        type = 'error';
        message = t('settings.childSessionInterrupted');
        break;
      case 'monitorFailed':
        type = 'error';
        message = t('settings.childSessionMonitorFailed', { error: event.detail });
        break;
    }
    addLog({ type, message: t('settings.childSessionLog', { message }) });
  });

  const runId = crypto.randomUUID().replaceAll('-', '');
  await invoke('start_in_child_session', { instanceId, config, runId, onEvent });
}
