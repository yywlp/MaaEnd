import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { Eye, EyeOff, Loader2, Play, Settings2, Square } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useAppStore } from '@/stores/appStore';

interface PreviewStatus {
  running?: boolean;
  attached?: boolean;
  viewOnly?: boolean;
  sessionExists?: boolean;
  desktopWidth?: number | null;
}

type Action =
  | { action: 'status' }
  | { action: 'embed'; x: number; y: number; w: number; h: number; value: string }
  | { action: 'park' }
  | { action: 'close' }
  | { action: 'view-only'; value: 'on' | 'off' | 'toggle' };

const control = (payload: Action) =>
  invoke<PreviewStatus>('control_child_session_preview', payload);

/**
 * 「子会话」页面：RDP ActiveX（mstscax）以 WS_CHILD 贴在预览槽上方，
 * 页面只负责把槽的屏幕坐标同步给 Rust 主线程，以及启动/停止/仅查看。
 */
export function ChildSessionPage() {
  const { t } = useTranslation();
  const setCurrentPage = useAppStore((s) => s.setCurrentPage);
  const slotRef = useRef<HTMLDivElement | null>(null);
  const boxRef = useRef<HTMLDivElement | null>(null);
  const [slotSize, setSlotSize] = useState<{ w: number; h: number }>({ w: 0, h: 0 });
  const startedRef = useRef(false);
  const lastSelfHealRef = useRef(0);
  const lastBoundsRef = useRef('');
  const parkedRef = useRef(false);
  const runningRef = useRef(false);
  const [started, setStarted] = useState(false);
  const [status, setStatus] = useState<PreviewStatus>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [runInChildSession, setRunInChildSession] = useState(
    () => localStorage.getItem('mxu.runInChildSession') === '1',
  );

  const syncBounds = useCallback(async () => {
    if (!startedRef.current) return;
    const slot = slotRef.current;
    if (!slot) return;
    try {
      const win = getCurrentWindow();
      // 只在窗口最小化时收起；页面隐藏交给 visibilitychange 重新同步（否则会漏掉 embed）
      if (await win.isMinimized()) {
        parkedRef.current = true;
        await control({ action: 'park' });
        return;
      }
      const rect = slot.getBoundingClientRect();
      if (rect.width < 64 || rect.height < 64) return;
      // 传 CSS 像素矩形 + CSS 视口尺寸，物理像素换算交给 Rust（躲开 DPI/zoom 差异）
      const x = Math.round(rect.left);
      const y = Math.round(rect.top);
      const w = Math.round(rect.width);
      const h = Math.round(rect.height);
      const key = `${x},${y},${w},${h}`;
      lastBoundsRef.current = key;
      await control({
        action: 'embed',
        x,
        y,
        w,
        h,
        value: `${Math.round(window.innerWidth)}x${Math.round(window.innerHeight)}`,
      });
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  // 布局变化 → bounds 同步（Rust 侧在主线程 STA 上移动/显示宿主窗口）
  useEffect(() => {
    let disposed = false;
    let timer: number | undefined;
    const schedule = () => {
      if (disposed || !startedRef.current) return;
      if (timer !== undefined) window.clearTimeout(timer);
      timer = window.setTimeout(() => void syncBounds(), 40);
    };

    // 回到这个页面时，如果 RDP 连接还在（只是被 park 了），直接接着显示
    void (async () => {
      try {
        // MXU_CHILD_SESSION_AUTOCONNECT=1 时进入页面即连接
        const hints = await invoke<{ autoConnect?: boolean }>('child_session_startup_hints');
        if (disposed) return;
        if (hints?.autoConnect && !startedRef.current) {
          startedRef.current = true;
          setStarted(true);
          schedule();
          return;
        }
        const current = await control({ action: 'status' });
        if (disposed || !current?.running) return;
        startedRef.current = true;
        setStarted(true);
        setStatus(current);
        schedule();
      } catch {
        /* 没有宿主时忽略 */
      }
    })();

    const slot = slotRef.current;
    const observer = slot ? new ResizeObserver(schedule) : null;
    if (slot && observer) observer.observe(slot);

    const win = getCurrentWindow();
    const unlisten = [win.onMoved(schedule), win.onResized(schedule)];
    const onVisibility = () => void schedule();
    document.addEventListener('visibilitychange', onVisibility);

    return () => {
      disposed = true;
      if (timer !== undefined) window.clearTimeout(timer);
      observer?.disconnect();
      document.removeEventListener('visibilitychange', onVisibility);
      unlisten.forEach((promise) => void promise.then((fn) => fn()).catch(() => {}));
      // 离开页面：把宿主窗口藏起来，连接保持，回来时重新 embed 即可恢复画面
      startedRef.current = false;
      void control({ action: 'park' }).catch(() => {});
    };
  }, [syncBounds]);

  // 预览槽尺寸：按容器算 16:9，避免 CSS 比例在 flex 容器里被撑爆
  useEffect(() => {
    const box = boxRef.current;
    if (!box) return;
    const measure = () => {
      // 用 clientWidth/clientHeight：不受内容溢出影响，避免「槽撑大容器→容器再撑大槽」的正反馈；
      // 高度再按「视口 − 槽顶部 − 底栏预留」兜一次，保证底部设置/仅查看栏不会被挤出可视区
      const boxRect = box.getBoundingClientRect();
      // 宽度锚定到父容器：box.clientWidth 会被内部内容撑大，不能作为上限
      const availW = Math.min(box.clientWidth, window.innerWidth - 48);
      const reserved = 96;
      const availH = Math.min(
        box.clientHeight,
        Math.max(0, window.innerHeight - boxRect.top - reserved),
      );
      const ratio = 16 / 9;
      let w = availW;
      let h = w / ratio;
      if (h > availH) {
        h = availH;
        w = h * ratio;
      }
      if (w > 0 && h > 0) setSlotSize({ w: Math.round(w), h: Math.round(h) });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(box);
    window.addEventListener('resize', measure);
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', measure);
    };
  }, []);

  // 槽矩形兜底轮询：窗口恢复尺寸 / 最大化时 resize 事件可能漏掉，1s 校准一次
  useEffect(() => {
    if (!started) return;
    const id = window.setInterval(() => {
      const slot = slotRef.current;
      if (!slot || !startedRef.current) return;
      const rect = slot.getBoundingClientRect();
      const key = `${Math.round(rect.left)},${Math.round(rect.top)},${Math.round(rect.width)},${Math.round(rect.height)}`;
      if (key !== lastBoundsRef.current) void syncBounds();
    }, 1000);
    return () => window.clearInterval(id);
  }, [started, syncBounds]);

  // 状态轮询
  useEffect(() => {
    if (!started) return;
    let disposed = false;
    const tick = async () => {
      try {
        const next = await control({ action: 'status' });
        if (disposed) return;
        const wasRunning = runningRef.current;
        runningRef.current = Boolean(next?.running);
        setStatus(next);
        setError(null);
        // 刚连上：再同步一次，让 Rust 量渲染面并把宿主收缩到实际尺寸
        if (!wasRunning && runningRef.current) void syncBounds();
        // 之前被 park（最小化/切页）过：回到可见状态就重新贴上去
        if (parkedRef.current && document.visibilityState === 'visible') {
          parkedRef.current = false;
          void syncBounds();
        }
        // 连接掉了（例如改尺寸重连失败）：重新 embed 触发一次重连，限频 4s
        if (startedRef.current && !next?.running) {
          const now = Date.now();
          if (now - lastSelfHealRef.current > 4000) {
            lastSelfHealRef.current = now;
            void syncBounds();
          }
        }
      } catch (err) {
        if (!disposed) setError(err instanceof Error ? err.message : String(err));
      }
    };
    void tick();
    const id = window.setInterval(() => void tick(), 1500);
    return () => {
      disposed = true;
      window.clearInterval(id);
    };
  }, [started]);

  const handleStart = async () => {
    setBusy(true);
    setError(null);
    startedRef.current = true;
    setStarted(true);
    try {
      await syncBounds();
    } finally {
      setBusy(false);
    }
  };

  const handleStop = async () => {
    setBusy(true);
    try {
      startedRef.current = false;
      setStarted(false);
      setStatus({});
      await control({ action: 'close' });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleViewOnly = async () => {
    try {
      const result = (await control({ action: 'view-only', value: 'toggle' })) as PreviewStatus;
      setStatus((prev) => ({ ...prev, viewOnly: result?.viewOnly ?? !prev.viewOnly }));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const toggleRunInChildSession = () => {
    const next = !runInChildSession;
    setRunInChildSession(next);
    localStorage.setItem('mxu.runInChildSession', next ? '1' : '0');
  };

  const viewOnly = status.viewOnly ?? true;
  const running = Boolean(status.running);

  return (
    <div className="flex h-full min-h-0 w-full min-w-0 flex-col gap-3 p-4">
      {/* 顶栏：标题 + 状态 + 启动/停止 */}
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2.5">
          <h1 className="text-base font-semibold text-text-primary">{t('childSession.title')}</h1>
          <span
            className={`rounded-full px-2 py-0.5 text-[11px] ${
              running
                ? 'bg-accent/15 text-accent'
                : busy
                  ? 'bg-bg-hover text-text-secondary'
                  : 'bg-bg-hover text-text-muted'
            }`}
          >
            {running
              ? t('childSession.stateRunning')
              : busy || started
                ? t('childSession.stateStarting')
                : t('childSession.stateIdle')}
          </span>
        </div>
        <button
          type="button"
          disabled={busy}
          onClick={() => void (started ? handleStop() : handleStart())}
          className={`flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium transition-colors disabled:opacity-50 ${
            started
              ? 'text-error hover:bg-error/10'
              : 'bg-accent text-white hover:bg-accent/90'
          }`}
        >
          {busy ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : started ? (
            <Square className="h-3.5 w-3.5" />
          ) : (
            <Play className="h-3.5 w-3.5" />
          )}
          <span>{started ? t('childSession.stop') : t('childSession.start')}</span>
        </button>
      </div>

      <p className="text-xs leading-relaxed text-text-muted">{t('childSession.description')}</p>

      {/* 16:9 预览区：宿主窗口由 Rust 侧摆放，这里只是占位 */}
      <div
        ref={boxRef}
        className="flex min-h-0 min-w-0 w-full flex-1 items-center justify-center overflow-hidden rounded-lg bg-black/40 p-2"
      >
        <div
          ref={slotRef}
          style={{ width: slotSize.w || undefined, height: slotSize.h || undefined }}
          className="relative flex items-center justify-center overflow-hidden rounded-md border border-white/10 bg-black"
        >
          {!running && (
            <div className="px-8 text-center text-xs leading-relaxed text-text-muted">
              {error ?? (started ? t('childSession.connecting') : t('childSession.idleHint'))}
            </div>
          )}
        </div>
      </div>

      {/* 底栏：左下角设置 + 右下角仅查看（对齐 ok-bd2） */}
      <div className="flex shrink-0 items-center justify-between gap-4">
        <button
          type="button"
          onClick={() => setShowSettings((prev) => !prev)}
          className="flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs text-text-secondary transition-colors hover:bg-bg-hover hover:text-text-primary"
        >
          <Settings2 className="h-3.5 w-3.5" />
          <span>{t('childSession.settings')}</span>
        </button>
        <label className="flex cursor-pointer items-center gap-2 text-xs text-text-secondary">
          {viewOnly ? <EyeOff className="h-3.5 w-3.5" /> : <Eye className="h-3.5 w-3.5" />}
          <span>{t('childSession.viewOnly')}</span>
          <input
            type="checkbox"
            className="sr-only"
            checked={viewOnly}
            disabled={!running}
            onChange={() => void handleViewOnly()}
          />
          <span
            className={`relative h-4 w-7 rounded-full transition-colors ${
              viewOnly ? 'bg-accent' : 'bg-bg-hover'
            } ${running ? '' : 'opacity-40'}`}
          >
            <span
              className={`absolute top-0.5 h-3 w-3 rounded-full bg-white transition-all ${
                viewOnly ? 'left-3.5' : 'left-0.5'
              }`}
            />
          </span>
        </label>
      </div>

      {showSettings && (
        <div className="rounded-md border border-border bg-bg-secondary p-3 text-xs">
          <label className="flex cursor-pointer items-start gap-2">
            <input
              type="checkbox"
              checked={runInChildSession}
              onChange={toggleRunInChildSession}
              className="mt-0.5"
            />
            <span>
              <span className="text-text-primary">{t('childSession.runInChildSession')}</span>
              <span className="ml-1 text-text-muted">{t('childSession.runInChildSessionHint')}</span>
            </span>
          </label>
          <button
            type="button"
            onClick={() => setCurrentPage('settings')}
            className="mt-2 text-accent hover:underline"
          >
            {t('childSession.moreSettings')}
          </button>
        </div>
      )}
    </div>
  );
}
