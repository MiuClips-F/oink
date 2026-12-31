import { useCallback, useEffect, useRef, useState } from 'react';
import type { CSSProperties } from 'react';
import { Button } from 'oink-ui';
import { inTauri } from '../api/transport';
import { shell } from '../api/client';
import type { DockGroup, StatusTrioSnapshot } from '../api/types';
import './status.css';
import { tr } from '../i18n';

export interface StatusDockPanelProps {
  onClose: () => void;
  version?: string;
  build?: string;
}

type GlyphName =
  | 'down' | 'up' | 'fan' | 'disk' | 'plug' | 'batteryBolt' | 'laptop' | 'phone' | 'bolt'
  | 'bulb' | 'moon' | 'network' | 'wifi' | 'shield' | 'bluetooth' | 'power' | 'refresh'
  | 'gear' | 'speaker' | 'mic' | 'sun' | 'chevron' | 'ellipsis' | 'close';

function Glyph({ name, size = 20, className }: { name: GlyphName; size?: number; className?: string }) {
  const stroke = { fill: 'none', stroke: 'currentColor', strokeWidth: 1.8, strokeLinecap: 'round' as const, strokeLinejoin: 'round' as const };
  let body;
  switch (name) {
    case 'down': body = <><path d="M12 4v16" /><path d="m6 14 6 6 6-6" /></>; break;
    case 'up': body = <><path d="M12 20V4" /><path d="m6 10 6-6 6 6" /></>; break;
    case 'fan': body = <><circle cx="12" cy="12" r="1.7" /><path d="M12 10.3C10.8 6 12 3.5 15 3.5c2 1.2 1.8 4.2-.3 6.3M13.7 12c4.3-1.2 6.8 0 6.8 3-1.2 2-4.2 1.8-6.3-.3M12 13.7c1.2 4.3 0 6.8-3 6.8-2-1.2-1.8-4.2.3-6.3M10.3 12C6 13.2 3.5 12 3.5 9c1.2-2 4.2-1.8 6.3.3" /></>; break;
    case 'disk': body = <><rect x="3" y="5" width="18" height="14" rx="3" /><path d="M3 11h18" /><circle cx="17" cy="15" r=".8" fill="currentColor" stroke="none" /></>; break;
    case 'plug': body = <><path d="M9 3v5M15 3v5M7 8h10v3a5 5 0 0 1-10 0V8Z" /><path d="M12 16v5" /></>; break;
    case 'batteryBolt': body = <><rect x="2" y="7" width="18" height="10" rx="3" fill="currentColor" stroke="none" /><path d="M22 10v4" /><path d="m13 8-3.2 5H12l-1 4 3.6-5.4h-2.3L13 8Z" fill="var(--st-card)" stroke="none" /></>; break;
    case 'laptop': body = <><rect x="4" y="5" width="16" height="11" rx="2" /><path d="M2 19h20" /></>; break;
    case 'phone': body = <><rect x="7" y="2.5" width="10" height="19" rx="2.2" /><path d="M11 18.5h2" /></>; break;
    case 'bolt': body = <path d="M13 2 4.5 14H11l-1 8 9-12h-6.5L13 2Z" fill="currentColor" stroke="none" />; break;
    case 'bulb': body = <><path d="M9 18h6M10 21h4" /><path d="M12 3a6 6 0 0 0-4 10c1 1 1.3 2 1.3 3h5.4c0-1 .3-2 1.3-3a6 6 0 0 0-4-10Z" /></>; break;
    case 'moon': body = <><path d="M20 15a8 8 0 1 1-9.5-11.5A7 7 0 0 0 20 15Z" /><path d="M16 6h3l-3 3h3M19 10h2.5L19 12.5h2.5" strokeWidth="1.2" /></>; break;
    case 'network': body = <><path d="M6 3h12v9H6zM9 3v3M12 3v3M15 3v3" /><path d="M9 12v5h6v-5M12 17v4" /></>; break;
    case 'wifi': body = <><path d="M3.5 9a12 12 0 0 1 17 0M6.8 12.4a7.5 7.5 0 0 1 10.4 0M10 15.7a3 3 0 0 1 4 0" /><circle cx="12" cy="19" r=".9" fill="currentColor" stroke="none" /></>; break;
    case 'shield': body = <><path d="M12 3 4.5 6v6c0 4.8 3 7.2 7.5 9 4.5-1.8 7.5-4.2 7.5-9V6L12 3Z" /><path d="M12 8v7" /></>; break;
    case 'bluetooth': body = <path d="m7 7 10 10-5 4V3l5 4L7 17" />; break;
    case 'power': body = <><path d="M12 3v9" /><path d="M6.5 6.5a8 8 0 1 0 11 0" /></>; break;
    case 'refresh': body = <><path d="M20 12a8 8 0 1 1-2.4-5.7" /><path d="M20 4v5h-5" /></>; break;
    case 'gear': body = <><circle cx="12" cy="12" r="3.1" /><path d="M12 2.8v3M12 18.2v3M2.8 12h3M18.2 12h3M5.5 5.5l2.1 2.1M16.4 16.4l2.1 2.1M18.5 5.5l-2.1 2.1M7.6 16.4l-2.1 2.1" /></>; break;
    case 'speaker': body = <><path d="M4 9h4l5-4v14l-5-4H4V9Z" /><path d="M16 9a4 4 0 0 1 0 6M18.5 6.5a7.5 7.5 0 0 1 0 11" /></>; break;
    case 'mic': body = <><rect x="9" y="3" width="6" height="11" rx="3" /><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21M8.5 21h7" /></>; break;
    case 'sun': body = <><circle cx="12" cy="12" r="4" /><path d="M12 2.5v2.2M12 19.3v2.2M2.5 12h2.2M19.3 12h2.2M5.3 5.3l1.6 1.6M17.1 17.1l1.6 1.6M18.7 5.3l-1.6 1.6M6.9 17.1l-1.6 1.6" /></>; break;
    case 'chevron': body = <path d="m9 5 7 7-7 7" />; break;
    case 'ellipsis': body = <><circle cx="5" cy="12" r="1.4" fill="currentColor" stroke="none" /><circle cx="12" cy="12" r="1.4" fill="currentColor" stroke="none" /><circle cx="19" cy="12" r="1.4" fill="currentColor" stroke="none" /></>; break;
    case 'close': body = <path d="m6 6 12 12M18 6 6 18" />; break;
  }
  return <svg className={className} width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" {...stroke}>{body}</svg>;
}

const number = (value: unknown, digits = 0) => typeof value === 'number' && Number.isFinite(value)
  ? value.toFixed(digits)
  : '—';

const record = (value: unknown): Record<string, unknown> | undefined => (
  value !== null && typeof value === 'object' ? value as Record<string, unknown> : undefined
);
const textValue = (value: unknown) => typeof value === 'string' && value.trim() ? value : null;
const numberValue = (value: unknown) => typeof value === 'number' && Number.isFinite(value) ? value : null;
const booleanValue = (value: unknown) => typeof value === 'boolean' ? value : null;

const firstText = (value: unknown, keys: string[]) => {
  const source = record(value);
  for (const key of keys) {
    const result = textValue(source?.[key]);
    if (result) return result;
  }
  return null;
};
const firstNumber = (value: unknown, keys: string[]) => {
  const source = record(value);
  for (const key of keys) {
    const result = numberValue(source?.[key]);
    if (result !== null) return result;
  }
  return null;
};

const bytesParts = (value: number | null) => {
  if (value === null) return { value: '—', unit: '' };
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let amount = value;
  let index = 0;
  while (amount >= 1024 && index < units.length - 1) { amount /= 1024; index += 1; }
  return {
    value: amount >= 10 || index === 0 ? amount.toFixed(0) : amount.toFixed(1),
    unit: units[index],
  };
};
const rate = (value: number | null) => {
  if (value === null) return '—';
  if (value < 1024 * 1024) return `${Math.round(value / 1024)} KB/s`;
  if (value < 1024 * 1024 * 1024) return `${(value / 1024 / 1024).toFixed(1)} MB/s`;
  return `${(value / 1024 / 1024 / 1024).toFixed(1)} GB/s`;
};
const watts = (value: number | null) => value === null ? '—' : `${value.toFixed(1)} W`;

const polar = (radius: number, angle: number) => {
  const radians = angle * Math.PI / 180;
  return [50 + radius * Math.cos(radians), 50 + radius * Math.sin(radians)];
};
const arc = (radius: number, start: number, end: number) => {
  const [sx, sy] = polar(radius, start);
  const [ex, ey] = polar(radius, end);
  return `M ${sx.toFixed(2)} ${sy.toFixed(2)} A ${radius} ${radius} 0 ${end - start > 180 ? 1 : 0} 1 ${ex.toFixed(2)} ${ey.toFixed(2)}`;
};

function Gauge({ percent, value, unit, label, color }: {
  percent: number | null;
  value: string;
  unit: string;
  label: string;
  color: string;
}) {
  const clamped = percent === null ? 0 : Math.max(0, Math.min(100, percent));
  const progressEnd = 135 + 270 * clamped / 100;
  return <article className="st-gauge-card">
    <div className="st-gauge">
      <svg viewBox="0 0 100 100" aria-hidden="true">
        <path d={arc(36.5, 135, 405)} className="st-gauge__track" />
        {clamped > 0.2 && <path d={arc(36.5, 135, progressEnd)} className="st-gauge__fill" style={{ stroke: color }} />}
      </svg>
      <span className="st-gauge__percent">{percent === null ? '—' : `${Math.round(percent)}%`}</span>
      <span className="st-gauge__reading"><strong>{value}</strong><small>{unit}</small></span>
    </div>
    <span className="st-gauge__label">{label}</span>
  </article>;
}

const rangeStyle = (value: number) => ({ '--pct': `${Math.max(0, Math.min(100, value))}%` }) as CSSProperties;

export function StatusDockPanel({ onClose, version, build }: StatusDockPanelProps) {
  const [snapshot, setSnapshot] = useState<StatusTrioSnapshot | null>(null);
  const [groups, setGroups] = useState<DockGroup[]>([]);
  const [loading, setLoading] = useState(true);
  const [message, setMessage] = useState<string | null>(null);
  const [groupName, setGroupName] = useState('工作应用');
  const [appPaths, setAppPaths] = useState('');
  const refreshRevision = useRef(0);
  const controlTimer = useRef<number | undefined>(undefined);

  const refresh = useCallback(async () => {
    if (!inTauri) {
      setLoading(false);
      setMessage('系统状态面板需要在 Oink 原生应用中运行');
      return;
    }
    setLoading(true);
    const revision = ++refreshRevision.current;
    try {
      const [nextSnapshot, nextGroups] = await Promise.all([
        shell.statusTrioSnapshot(),
        shell.dockGroupsList(),
      ]);
      if (revision === refreshRevision.current) {
        setSnapshot(nextSnapshot);
        setGroups(nextGroups);
      }
    } catch (error) {
      setMessage(error instanceof Error ? error.message : '读取系统状态失败');
    } finally {
      if (revision === refreshRevision.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => { void refresh(); }, 5_000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const setControl = async (control: string, value: boolean | number) => {
    try {
      setMessage(null);
      await shell.setStatusTrioControl(control, value);
      await refresh();
    } catch (error) {
      setMessage(typeof error === 'string' ? error : error instanceof Error ? error.message : '系统控制未执行');
    }
  };
  const chargeToFull = async () => {
    try {
      setMessage(null);
      await shell.setStatusTrioControl('charge_to_full', true);
      setMessage(tr('已请求立即充满电'));
      await refresh();
    } catch (error) {
      setMessage(typeof error === 'string' ? error : error instanceof Error ? error.message : '系统控制未执行');
    }
  };
  const queueControl = (control: string, value: number) => {
    if (controlTimer.current !== undefined) window.clearTimeout(controlTimer.current);
    controlTimer.current = window.setTimeout(() => { void setControl(control, value); }, 180);
  };

  const createGroup = async () => {
    const paths = appPaths.split(/\n|,/).map(path => path.trim()).filter(Boolean);
    if (!groupName.trim() || paths.length === 0) {
      setMessage('请填写分组名称和至少一个 .app 路径');
      return;
    }
    try {
      await shell.dockGroupCreate(groupName, paths);
      setAppPaths('');
      setMessage('已创建 Oink Dock 实体分组');
      await refresh();
    } catch (error) {
      setMessage(error instanceof Error ? error.message : 'Dock 分组创建失败');
    }
  };

  const cpu = record(snapshot?.cpu);
  const ram = record(snapshot?.ram);
  const disk = record(snapshot?.disk);
  const battery = snapshot?.battery;
  const volume = snapshot?.volume;
  const display = snapshot?.display;
  const network = snapshot?.network;
  const vpn = snapshot?.vpn;
  const gpu = snapshot?.gpu;
  const fan = snapshot?.fan;
  const bluetooth = snapshot?.bluetooth;
  const audioInput = snapshot?.audio_input;
  const audioOutput = snapshot?.audio_output;

  const cpuPercent = firstNumber(cpu, ['usage_percent']);
  const cpuTemperature = firstNumber(cpu, ['temperature_c']);
  const gpuPercent = numberValue(gpu?.usage_percent);
  const gpuTemperature = numberValue(gpu?.temperature_c);
  const ramPercent = firstNumber(ram, ['used_percent']);
  const ramUsed = firstNumber(ram, ['used_bytes']);
  const diskPercent = firstNumber(disk, ['used_percent']);
  const diskUsed = firstNumber(disk, ['used_bytes']);
  const diskRead = firstNumber(disk, ['read_bytes_per_second']);
  const diskWrite = firstNumber(disk, ['write_bytes_per_second']);
  const networkDown = firstNumber(network, ['download_bytes_per_second', 'download_bps', 'rx_bytes_per_second', 'rx_bps']);
  const networkUp = firstNumber(network, ['upload_bytes_per_second', 'upload_bps', 'tx_bytes_per_second', 'tx_bps']);
  const networkService = firstText(network, ['service_name']);
  const networkInterface = firstText(network, ['interface']);
  const networkIp = firstText(network, ['ip_address']);
  const fanRpm = numberValue(fan?.maximum_rpm) ?? numberValue(fan?.average_rpm);
  const diskActivity = diskRead === null && diskWrite === null ? null : (diskRead ?? 0) + (diskWrite ?? 0);
  const ramParts = bytesParts(ramUsed);
  const diskParts = bytesParts(diskUsed);

  const batteryPercent = numberValue(battery?.percent);
  const batteryCharging = booleanValue(battery?.charging) === true;
  const batterySource = textValue(battery?.power_source);
  const batterySubtitle = batterySource?.toLowerCase().includes('ac')
    ? tr('已连接电源')
    : batteryCharging
      ? tr('充电中')
      : batterySource?.toLowerCase().includes('battery')
        ? tr('使用电池')
        : '—';
  const inputPower = numberValue(battery?.input_power_watts);
  const systemPower = numberValue(battery?.system_power_watts);
  const batteryPower = numberValue(battery?.battery_power_watts);
  const batteryDischarging = !batteryCharging && batteryPower !== null && batteryPower < -0.2;
  const batteryPowerMagnitude = batteryPower === null ? null : Math.abs(batteryPower);

  const keepAwake = booleanValue(display?.keep_awake);
  const lidAwake = booleanValue(display?.lid_sleep_prevented) ?? booleanValue(display?.sleep_disabled);
  const stateLabel = (value: boolean | null) => value === null ? tr('不可用') : value ? tr('已开启') : tr('已关闭');
  const vpnConnected = booleanValue(vpn?.connected);
  const pairedNames = Array.isArray(bluetooth?.paired_names)
    ? bluetooth.paired_names.filter((name): name is string => typeof name === 'string' && name.length > 0)
    : [];
  const connectedNames = Array.isArray(bluetooth?.names)
    ? bluetooth.names.filter((name): name is string => typeof name === 'string' && name.length > 0)
    : [];
  const bluetoothNames = [...connectedNames, ...pairedNames.filter(name => !connectedNames.includes(name))];
  const outputVolume = numberValue(volume?.output_volume) ?? 0;
  const inputVolume = numberValue(volume?.input_volume) ?? 0;
  const outputMuted = booleanValue(volume?.output_muted) === true;
  const brightnessPercent = Math.round((numberValue(display?.brightness) ?? 0.5) * 100);
  const defaultInputName = textValue(audioInput?.default_name) ?? textValue(volume?.input_device);
  const defaultOutputName = textValue(audioOutput?.default_name) ?? textValue(volume?.output_device);
  const displayName = display?.is_builtin ? tr('内建视网膜显示器') : (textValue(display?.primary_name) ?? tr('显示器'));
  const lowPower = snapshot?.low_power === true;
  const highPower = snapshot?.high_power === true;

  return <section className="status-dock" aria-label={tr('系统状态与程序坞')}>
    <div className="status-dock__scroll">
      <div className="st-panel">
        <div className="st-toolbar">
          <span className="st-toolbar__title">{tr('系统状态')}</span>
          <div className="st-toolbar__actions">
            <button type="button" className="st-icon-btn" aria-label={tr('刷新系统状态')} onClick={() => { void refresh(); }}>
              <Glyph name="refresh" size={17} className={loading ? 'st-spin' : undefined} />
            </button>
            <button type="button" className="st-icon-btn" aria-label={tr('返回设备视图')} onClick={onClose}>
              <Glyph name="close" size={17} />
            </button>
          </div>
        </div>

        {message && <div className="st-message" role="status">{message}</div>}

        <div className="st-gauges">
          <Gauge percent={cpuPercent} value={cpuTemperature === null ? '—' : number(cpuTemperature, 0)} unit={cpuTemperature === null ? '' : '°'} label="CPU" color="#63c465" />
          <Gauge percent={gpuPercent} value={gpuTemperature === null ? '—' : number(gpuTemperature, 0)} unit={gpuTemperature === null ? '' : '°'} label="GPU" color="#4b9cff" />
          <Gauge percent={ramPercent} value={ramParts.value} unit={ramParts.unit} label="RAM" color="#9c7df3" />
          <Gauge percent={diskPercent} value={diskParts.value} unit={diskParts.unit} label="SSD" color="#a6a6ab" />
        </div>

        <div className="st-activity">
          <span className="st-activity__item"><Glyph name="down" size={15} /><b>{rate(networkDown)}</b></span>
          <span className="st-activity__item"><Glyph name="up" size={15} /><b>{rate(networkUp)}</b></span>
          <span className="st-activity__item"><Glyph name="fan" size={16} /><b>{fanRpm === null ? '—' : `${number(fanRpm)} RPM`}</b></span>
          <span className="st-activity__item"><Glyph name="disk" size={16} /><b>{rate(diskActivity)}</b></span>
        </div>

        <section className="st-battery" aria-label={tr('电池')}>
          <div className="st-battery__head">
            <span className="st-battery__icon"><Glyph name="batteryBolt" size={31} /></span>
            <div className="st-battery__title">
              <strong>{tr('电池')}{batteryPercent === null ? '' : ` · ${number(batteryPercent)}%`}</strong>
              <small>{batterySubtitle}</small>
            </div>
            <span className="st-battery__spacer" />
            <span className="st-chevron"><Glyph name="chevron" size={19} /></span>
            <button type="button" className="st-icon-btn st-icon-btn--muted" aria-label={tr('刷新系统状态')} onClick={() => { void refresh(); }}>
              <Glyph name="gear" size={20} />
            </button>
          </div>

          <div className="st-power-row">
            <article className="st-power-tile">
              <Glyph name="plug" size={25} />
              <div><strong>{watts(inputPower)}</strong><small>{tr('充电器输入')}</small></div>
            </article>
            <article className="st-power-tile st-power-tile--gray">
              <Glyph name="batteryBolt" size={28} />
              <div><strong>{watts(batteryPowerMagnitude)}</strong><small>{batteryCharging ? tr('充电中') : batteryDischarging ? tr('放电中') : tr('未在充电')}</small></div>
            </article>
            <article className="st-power-tile st-power-tile--blue">
              <Glyph name="laptop" size={25} />
              <div><strong>{watts(systemPower)}</strong><small>{tr('整机功耗')}</small></div>
            </article>
          </div>

          <button type="button" className="st-charge-button" onClick={() => { void chargeToFull(); }}>
            <Glyph name="bolt" size={20} />
            <span>{tr('立即充满电')}</span>
          </button>
        </section>

        <div className="st-screen-grid">
          <button type="button" className={`st-screen-tile${keepAwake === true ? ' is-on' : ''}`} onClick={() => { void setControl('keep_awake', keepAwake !== true); }}>
            <span className="st-screen-tile__dots"><Glyph name="ellipsis" size={16} /></span>
            <Glyph name="bulb" size={30} />
            <strong>{tr('屏幕常亮')}</strong>
            <small>{stateLabel(keepAwake)}</small>
          </button>
          <button type="button" className={`st-screen-tile${lidAwake === true ? ' is-on' : ''}`} onClick={() => { void setControl('sleep_disabled', lidAwake !== true); }}>
            <span className="st-screen-tile__dots"><Glyph name="ellipsis" size={16} /></span>
            <Glyph name="moon" size={30} />
            <strong>{tr('合盖不睡')}</strong>
            <small>{stateLabel(lidAwake)}</small>
          </button>
        </div>

        <section className="st-rows" aria-label={tr('网络')}>
          <div className="st-row">
            <span className="st-row__icon"><Glyph name={network?.is_wifi ? 'wifi' : 'network'} size={27} /></span>
            <div className="st-row__text">
              <strong>{networkService ?? networkInterface ?? tr('网络')}</strong>
              <small>{[networkIp, networkInterface].filter(Boolean).join(' · ') || tr('不可用')}</small>
            </div>
            <span className="st-chevron"><Glyph name="chevron" size={19} /></span>
            <button type="button" className="st-icon-btn st-icon-btn--muted" aria-label={tr('刷新系统状态')} onClick={() => { void refresh(); }}>
              <Glyph name="gear" size={20} />
            </button>
          </div>

          <div className="st-row">
            <span className="st-row__icon"><Glyph name="shield" size={27} /></span>
            <div className="st-row__text">
              <strong>VPN</strong>
              <small>{vpnConnected === true ? (textValue(vpn?.name) ?? tr('已连接')) : vpnConnected === false ? tr('未连接') : tr('不可用')}</small>
            </div>
            <span className="st-chevron"><Glyph name="chevron" size={19} /></span>
          </div>
        </section>

        <section className="st-bluetooth" aria-label={tr('蓝牙')}>
          <div className="st-bluetooth__head">
            <span className="st-row__icon"><Glyph name="bluetooth" size={27} /></span>
            <div className="st-row__text">
              <strong>{tr('蓝牙')}</strong>
              <small>{connectedNames.length > 0 ? connectedNames.join('、') : tr('无已连接设备')}</small>
            </div>
            <span className="st-bluetooth__tools">
              <button type="button" className="st-icon-btn st-icon-btn--blue" aria-label={tr('蓝牙')} onClick={() => { void refresh(); }}><Glyph name="power" size={21} /></button>
              <button type="button" className="st-icon-btn st-icon-btn--muted" aria-label={tr('刷新系统状态')} onClick={() => { void refresh(); }}><Glyph name="refresh" size={20} /></button>
              <button type="button" className="st-icon-btn st-icon-btn--muted" aria-label={tr('设置')} onClick={() => setMessage(tr('私有接口未接入'))}><Glyph name="gear" size={20} /></button>
            </span>
          </div>
          {bluetoothNames.length > 0 && <div className="st-devices">
            {bluetoothNames.map((name, index) => <div className="st-device" key={`${name}-${index}`}>
              <span className="st-device__badge"><Glyph name={index % 2 === 0 ? 'laptop' : 'phone'} size={21} /></span>
              <span>{name}</span>
            </div>)}
          </div>}
        </section>

        <section className="st-audio" aria-label={tr('音频')}>
          <div className="st-slider-row">
            <span className="st-slider-row__icon"><Glyph name="speaker" size={23} /></span>
            <input className="st-range" type="range" min="0" max="100" step="1" value={outputVolume} style={rangeStyle(outputVolume)} aria-label={tr('输出音量')} aria-valuetext={`${number(outputVolume)}%`} onChange={event => { queueControl('output_volume', Number(event.target.value)); }} />
            <output>{outputMuted ? tr('已静音') : `${number(outputVolume)}%`}</output>
            <button type="button" className="st-icon-btn st-icon-btn--muted" aria-label={tr('输出音量')} onClick={() => setMessage(defaultOutputName ?? tr('音频输出'))}><Glyph name="gear" size={20} /></button>
          </div>
          <div className="st-slider-row">
            <span className="st-slider-row__icon"><Glyph name="mic" size={23} /></span>
            <input className="st-range" type="range" min="0" max="100" step="1" value={inputVolume} style={rangeStyle(inputVolume)} aria-label={tr('输入音量')} aria-valuetext={`${number(inputVolume)}%`} onChange={event => { queueControl('input_volume', Number(event.target.value)); }} />
            <output>{number(inputVolume)}%</output>
            <button type="button" className="st-icon-btn st-icon-btn--muted" aria-label={tr('输入音量')} onClick={() => setMessage(defaultInputName ?? tr('麦克风'))}><Glyph name="gear" size={20} /></button>
          </div>
          {defaultInputName && <div className="st-device st-device--default">
            <span className="st-device__badge st-device__badge--blue"><Glyph name="mic" size={21} /></span>
            <span>{defaultInputName}</span>
          </div>}
        </section>

        <section className="st-display" aria-label={tr('亮度')}>
          <div className="st-slider-row">
            <span className="st-slider-row__icon"><Glyph name="sun" size={24} /></span>
            <div className="st-range-wrap">
              <input className="st-range" type="range" min="0" max="100" step="1" value={brightnessPercent} style={rangeStyle(brightnessPercent)} aria-label={`${tr('亮度')} · ${displayName}`} aria-valuetext={`${brightnessPercent}%`} title={displayName} onChange={event => { queueControl('brightness', Number(event.target.value) / 100); }} />
            </div>
            <output>{brightnessPercent}%</output>
            <button type="button" className="st-icon-btn st-icon-btn--muted" aria-label={tr('亮度')} onClick={() => setMessage(displayName)}><Glyph name="gear" size={20} /></button>
          </div>
        </section>

        <footer className="st-footer">
          <span className="st-footer__item"><Glyph name="gear" size={19} /><span>{tr('设置')}…</span></span>
          <span className="st-footer__item">{version ? `${version}${build ? ` (${build})` : ''}` : 'Oink'}<span className="st-footer__more"><Glyph name="ellipsis" size={17} /></span></span>
        </footer>

        <section className="st-dock-section" aria-labelledby="dock-groups-title">
          <div className="st-dock-section__head">
            <h3 id="dock-groups-title">{tr('Oink Dock 分组')}</h3>
            <span>{groups.length}</span>
          </div>
          <div className="dock-groups">
            {groups.length === 0 && <p className="status-dock__empty">{tr('还没有分组。选择两个或更多应用路径创建一个真实的实体应用文件夹。')}</p>}
            {groups.map(group => <article className="dock-group" key={group.name}>
              <div><strong>{group.name}</strong><span>{tr('{0} 个应用 · APFS 克隆', group.app_paths.length)}</span></div>
              <div className="dock-group__actions"><Button variant="ghost" size="sm" onClick={() => { void shell.dockGroupOpen(group.name); }}>{tr('打开')}</Button><Button variant="ghost" size="sm" onClick={() => { void shell.dockGroupReveal(group.name); }}>{tr('定位')}</Button></div>
            </article>)}
          </div>
          <div className="dock-create">
            <label><span>{tr('分组名称')}</span><input value={groupName} onChange={event => setGroupName(event.target.value)} placeholder={tr('设计工具')} /></label>
            <label><span>{tr('应用路径')}</span><textarea value={appPaths} onChange={event => setAppPaths(event.target.value)} placeholder="/Applications/App.app, /Applications/Other.app" rows={2} /></label>
            <Button variant="accent" size="sm" onClick={() => { void createGroup(); }}>{tr('创建实体分组')}</Button>
          </div>
        </section>

        <details className="st-advanced">
          <summary>{tr('更多系统控制')}</summary>
          <div className="st-advanced__body">
            <Button variant={lowPower ? 'accent' : 'ghost'} size="sm" aria-pressed={lowPower} onClick={() => { void setControl('low_power', !lowPower); }}>{tr('低电量模式')}</Button>
            <Button variant={highPower ? 'accent' : 'ghost'} size="sm" aria-pressed={highPower} disabled={snapshot?.high_power == null} onClick={() => { void setControl('high_power', !highPower); }}>{tr('高性能模式')}</Button>
          </div>
        </details>
      </div>
    </div>
  </section>;
}
