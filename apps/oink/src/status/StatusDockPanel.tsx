import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Button, Icon, Tooltip } from 'oink-ui';
import { inTauri } from '../api/transport';
import { shell } from '../api/client';
import type { DockGroup, StatusTrioSnapshot } from '../api/types';
import './status.css';
import { tr } from '../i18n';

export interface StatusDockPanelProps {
  onClose: () => void;
}

const number = (value: unknown, digits = 0) => typeof value === 'number' && Number.isFinite(value)
  ? value.toFixed(digits)
  : '—';

const percent = (value: unknown) => typeof value === 'number' && Number.isFinite(value)
  ? `${Math.round(value)}%`
  : '—';

const bytes = (value: unknown) => {
  if (typeof value !== 'number' || !Number.isFinite(value)) return '—';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let amount = value;
  let unit = 0;
  while (amount >= 1024 && unit < units.length - 1) { amount /= 1024; unit += 1; }
  return `${amount.toFixed(amount >= 10 || unit === 0 ? 0 : 1)} ${units[unit]}`;
};

const record = (value: unknown): Record<string, unknown> | undefined => (
  value !== null && typeof value === 'object' ? value as Record<string, unknown> : undefined
);

const textValue = (value: unknown) => typeof value === 'string' && value.trim() ? value : null;

const numberValue = (value: unknown) => typeof value === 'number' && Number.isFinite(value) ? value : null;

const booleanValue = (value: unknown) => typeof value === 'boolean' ? value : null;

const firstText = (value: Record<string, unknown> | undefined, keys: string[]) => {
  for (const key of keys) {
    const result = textValue(value?.[key]);
    if (result) return result;
  }
  return null;
};

const firstNumber = (value: Record<string, unknown> | undefined, keys: string[]) => {
  for (const key of keys) {
    const result = numberValue(value?.[key]);
    if (result !== null) return result;
  }
  return null;
};

const rate = (value: number | null) => value === null ? null : `${bytes(value)}/s`;

export function StatusDockPanel({ onClose }: StatusDockPanelProps) {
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
        setMessage(null);
      }
    } catch (error) {
      setMessage(error instanceof Error ? error.message : '读取系统状态失败');
    } finally {
      if (revision === refreshRevision.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => { void refresh(); }, 10_000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const setControl = async (control: string, value: boolean | number) => {
    try {
      await shell.setStatusTrioControl(control, value);
      await refresh();
    } catch (error) {
      setMessage(error instanceof Error ? error.message : '系统控制未执行');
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

  const cpu = snapshot?.cpu as Record<string, unknown> | undefined;
  const ram = snapshot?.ram as Record<string, unknown> | undefined;
  const disk = snapshot?.disk as Record<string, unknown> | undefined;
  const battery = record(snapshot?.battery);
  const volume = record(snapshot?.volume);
  const display = record(snapshot?.display);
  const network = record(snapshot?.network);
  const vpn = record(snapshot?.vpn);
  const gpu = snapshot?.gpu;
  const fan = snapshot?.fan;
  const wifi = snapshot?.wifi;
  const bluetooth = snapshot?.bluetooth;
  const audioInput = snapshot?.audio_input;
  const audioOutput = snapshot?.audio_output;
  const thermal = snapshot?.thermal;
  const outputVolume = typeof volume?.output_volume === 'number' ? volume.output_volume : 0;
  const inputVolume = typeof volume?.input_volume === 'number' ? volume.input_volume : 0;
  const lowPower = snapshot?.low_power === true;
  const highPower = snapshot?.high_power === true;
  const batteryPercent = firstNumber(battery, ['percent', 'battery_percent']);
  const batteryCharging = booleanValue(battery?.charging);
  const batterySource = firstText(battery, ['power_source', 'source']);
  const batteryTime = firstText(battery, ['time_remaining', 'remaining_time']);
  const inputPower = firstNumber(battery, ['input_power_watts', 'input_power']);
  const systemPower = firstNumber(battery, ['system_power_watts', 'system_power']);
  const batteryPower = firstNumber(battery, ['battery_power_watts']);
  const adapterWatts = firstNumber(battery, ['adapter_watts']);
  const cpuTemperature = firstNumber(cpu, ['temperature_c']);
  const ramPercent = firstNumber(ram, ['used_percent']);
  const swapUsed = firstNumber(ram, ['swap_used_bytes']);
  const swapTotal = firstNumber(ram, ['swap_total_bytes']);
  const diskRead = firstNumber(disk, ['read_bytes_per_second']);
  const diskWrite = firstNumber(disk, ['write_bytes_per_second']);
  const diskUsed = firstNumber(disk, ['used_bytes']);
  const networkDown = firstNumber(network, ['download_bytes_per_second', 'download_bps', 'rx_bytes_per_second', 'rx_bps']);
  const networkUp = firstNumber(network, ['upload_bytes_per_second', 'upload_bps', 'tx_bytes_per_second', 'tx_bps']);
  const networkService = firstText(network, ['service_name']);
  const networkInterface = firstText(network, ['interface']);
  const networkIp = firstText(network, ['ip_address']);
  const vpnConnected = booleanValue(vpn?.connected);
  const outputMuted = booleanValue(volume?.output_muted) === true;
  const keepAwake = booleanValue(display?.keep_awake);
  const sleepDisabled = booleanValue(display?.sleep_disabled);
  const airpodsHelperReady = snapshot?.airpods?.helper_ready === true;
  const displayBrightness = firstNumber(display, ['brightness']);
  const displayCount = firstNumber(display, ['display_count']);
  const primaryName = firstText(display, ['primary_name']);
  const displayBuiltin = booleanValue(display?.is_builtin) === true;
  const resolution = firstText(display, ['resolution']);
  const fanText = fan?.fanless
    ? tr('无风扇')
    : fan?.maximum_rpm != null
      ? `${number(fan.maximum_rpm)} RPM${fan.maximum_limit_rpm != null ? ` / ${number(fan.maximum_limit_rpm)} RPM` : ''}`
      : tr('不可用');
  const metrics = useMemo(() => [
    ['CPU', `${percent(cpu?.usage_percent)}${cpuTemperature !== null ? ` · ${number(cpuTemperature, 1)}°C` : ''}`, 'status-card__value--accent'],
    ['GPU', `${gpu?.usage_percent != null ? `${number(gpu.usage_percent)}%` : '—'}${gpu?.temperature_c != null ? ` · ${number(gpu.temperature_c, 1)}°C` : ''}`, ''],
    ['内存', `${ramPercent !== null ? `${number(ramPercent)}% · ` : ''}${bytes(ram?.used_bytes)} / ${bytes(ram?.total_bytes)}`, ''],
    ['SSD', `${percent(disk?.used_percent)} · ${bytes(diskUsed)}`, ''],
    [tr('风扇'), fanText, ''],
    [tr('磁盘读写'), `↓ ${rate(diskRead) ?? '—'} · ↑ ${rate(diskWrite) ?? '—'}`, ''],
    [tr('网络吞吐'), `↓ ${rate(networkDown) ?? '—'} · ↑ ${rate(networkUp) ?? '—'}`, ''],
    [tr('电池'), batteryPercent === null ? '—' : `${number(batteryPercent)}%${batteryCharging === true ? ` · ${tr('充电中')}` : ''}`, ''],
  ] as const, [batteryCharging, batteryPercent, cpu, cpuTemperature, disk, diskUsed, diskRead, diskWrite, fanText, gpu, networkDown, networkUp, ram, ramPercent]);

  return <section className="status-dock" aria-label={tr('系统状态与程序坞')}>
    <header className="status-dock__header">
      <div>
        <p className="status-dock__eyebrow">{tr('系统状态')}</p>
        <h2>{tr('系统状态与程序坞')}</h2>
        <p className="status-dock__sub">{tr('状态采样、音频控制和 Oink Dock 分组都在这里。')}</p>
      </div>
      <div className="status-dock__actions">
          <Tooltip interactive={false} content={tr('刷新')} placement="bottom">
          <Button variant="ghost" size="sm" iconOnly aria-label={tr('刷新系统状态')} onClick={() => { void refresh(); }}>
            <Icon name="refresh" />
          </Button>
        </Tooltip>
        <Button variant="ghost" size="sm" aria-label={tr('返回设备视图')} onClick={onClose}>{tr('返回设备视图')}</Button>
      </div>
    </header>

    {message && <div className="status-dock__message" role="status">{message}</div>}
    {loading && !snapshot && <div className="status-dock__loading" role="status">{tr('正在读取…')}</div>}

    <div className="status-dock__scroll">
      <section className="status-dock__section" aria-labelledby="status-overview-title">
        <div className="status-dock__section-title"><h3 id="status-overview-title">{tr('本机概览')}</h3><span>{snapshot ? tr('已更新') : tr('等待数据')}</span></div>
        <div className="status-cards">
          {metrics.map(([label, value, tone]) => <article className="status-card" key={label}>
            <span className="status-card__label">{label}</span><strong className={`status-card__value ${tone}`}>{value}</strong>
          </article>)}
        </div>
      </section>

      <section className="status-dock__section" aria-labelledby="status-controls-title">
        <div className="status-dock__section-title"><h3 id="status-controls-title">{tr('系统控制')}</h3><span>macOS</span></div>
        <div className="status-controls">
          <label className="status-control"><span>{tr('输出音量')}</span><input aria-label={tr('输出音量')} aria-valuetext={`${number(outputVolume)}%`} type="range" min="0" max="100" value={outputVolume} onChange={event => { queueControl('output_volume', Number(event.target.value)); }} /><output>{number(outputVolume)}%</output></label>
          <label className="status-control"><span>{tr('输入音量')}</span><input aria-label={tr('输入音量')} aria-valuetext={`${number(inputVolume)}%`} type="range" min="0" max="100" value={inputVolume} onChange={event => { queueControl('input_volume', Number(event.target.value)); }} /><output>{number(inputVolume)}%</output></label>
          <div className="status-control__toggles">
            <Button variant={lowPower ? 'accent' : 'ghost'} size="sm" aria-pressed={lowPower} onClick={() => { void setControl('low_power', !lowPower); }}>{tr('低电量模式')}</Button>
            <Button variant={highPower ? 'accent' : 'ghost'} size="sm" aria-pressed={highPower} disabled={snapshot?.high_power == null} onClick={() => { void setControl('high_power', !highPower); }}>{tr('高性能模式')}</Button>
            <Button variant={sleepDisabled === true ? 'accent' : 'ghost'} size="sm" aria-pressed={sleepDisabled === true} disabled={sleepDisabled === null} onClick={() => { void setControl('sleep_disabled', sleepDisabled !== true); }}>{tr('禁止系统睡眠')}</Button>
          </div>
           <div className="status-control__display"><span>{tr('内建显示器亮度')}</span><input aria-label={tr('内建显示器亮度')} aria-valuetext={`${Math.round((typeof display?.brightness === 'number' ? display.brightness : 0.5) * 100)}%`} type="range" min="0" max="1" step="0.01" value={typeof display?.brightness === 'number' ? display.brightness : 0.5} onChange={event => { queueControl('brightness', Number(event.target.value)); }} /></div>
        </div>
      </section>

      <section className="status-dock__section" aria-labelledby="status-trio-title">
        <div className="status-dock__section-title"><h3 id="status-trio-title">{tr('Status Trio 设备')}</h3><span>{tr('公开系统数据')}</span></div>
        <div className="status-cards status-cards--compact">
           <article className="status-card"><span className="status-card__label">{tr('网络')}</span><strong className="status-card__value">{networkService ?? tr('不可用')}</strong><small>{[networkInterface, networkIp].filter(Boolean).join(' · ') || tr('公开接口不可用')}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('Wi‑Fi')}</span><strong className="status-card__value">{wifi?.associated ? String(wifi.ssid ?? tr('已连接')) : tr('未连接')}</strong><small>{[wifi?.interface, wifi?.ip_address ? `${tr('IP 地址')} ${wifi.ip_address}` : null].filter(Boolean).join(' · ') || '—'}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('蓝牙')}</span><strong className="status-card__value">{typeof bluetooth?.connected_count === 'number' ? (bluetooth.connected_count > 0 ? tr('{0} 台设备', bluetooth.connected_count) : tr('无已连接设备')) : '—'}</strong><small>{[Array.isArray(bluetooth?.names) && bluetooth.names.length ? bluetooth.names.join('、') : null, Array.isArray(bluetooth?.paired_names) && bluetooth.paired_names.length ? `${tr('已配对')}: ${bluetooth.paired_names.join('、')}` : null].filter(Boolean).join(' · ') || '—'}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('麦克风')}</span><strong className="status-card__value">{String(audioInput?.default_name ?? '—')}</strong><small>{tr('输入音量')} {inputVolume}% · {typeof audioInput?.count === 'number' ? tr('{0} 个设备', audioInput.count) : '—'}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('热状态')}</span><strong className="status-card__value">{thermal?.warning_level ?? tr('无警告')}</strong><small>{thermal?.performance_warning_level ?? '—'}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('网络吞吐')}</span><strong className="status-card__value">{networkDown === null && networkUp === null ? tr('不可用') : `${tr('下载')} ${rate(networkDown) ?? '—'}`}</strong><small>{networkDown === null && networkUp === null ? tr('公开接口不可用') : `${tr('上传')} ${rate(networkUp) ?? '—'}`}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('VPN')}</span><strong className="status-card__value">{vpnConnected === null ? tr('不可用') : vpnConnected ? tr('已连接') : tr('未连接')}</strong><small>{firstText(vpn, ['name', 'status']) ?? (vpnConnected === null ? tr('公开接口不可用') : tr('系统状态'))}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('音频输出')}</span><strong className="status-card__value">{outputMuted ? tr('已静音') : `${number(outputVolume)}%`}</strong><small>{String(audioOutput?.default_name ?? firstText(volume, ['output_device', 'device_name']) ?? tr('音量'))}</small></article>
         </div>
       </section>

       <section className="status-dock__section" aria-labelledby="status-power-title">
         <div className="status-dock__section-title"><h3 id="status-power-title">{tr('电源与显示')}</h3><span>{tr('公开系统数据')}</span></div>
         <div className="status-cards status-cards--compact">
           <article className="status-card"><span className="status-card__label">{tr('电池详情')}</span><strong className="status-card__value">{batterySource ?? tr('未知')}</strong><small>{[batteryTime ? `${tr('剩余时间')} ${batteryTime}` : null, batteryCharging === null ? null : batteryCharging ? tr('充电中') : tr('未充电')].filter(Boolean).join(' · ') || '—'}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('整机功耗')}</span><strong className="status-card__value">{systemPower === null ? tr('不可用') : `${number(systemPower, 1)} W`}</strong><small>{inputPower === null ? tr('输入功率不可用') : `${tr('输入功率')} ${number(inputPower, 1)} W`}{adapterWatts !== null ? ` · ${tr('适配器')} ${number(adapterWatts)} W` : ''}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('电池功率')}</span><strong className="status-card__value">{batteryPower === null ? tr('不可用') : `${number(batteryPower, 1)} W`}</strong><small>{[ramPercent !== null ? `${tr('内存')} ${number(ramPercent)}%` : null, swapUsed !== null && swapTotal !== null ? `${tr('交换空间')} ${bytes(swapUsed)} / ${bytes(swapTotal)}` : null].filter(Boolean).join(' · ') || '—'}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('屏幕常亮')}</span><strong className="status-card__value">{keepAwake === null ? tr('不可用') : keepAwake ? tr('已启用') : tr('未启用')}</strong><small>{sleepDisabled === null ? tr('系统睡眠') + ' ' + tr('不可用') : `${tr('系统睡眠')} ${sleepDisabled ? tr('已禁用') : tr('已启用')}`} · {tr('合盖睡眠')} {tr('不可用')}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('显示器')}</span><strong className="status-card__value">{displayBuiltin ? tr('内建显示器') : primaryName ?? (displayCount !== null ? tr('{0} 台设备', displayCount) : tr('不可用'))}</strong><small>{[displayBrightness !== null ? `${tr('亮度')} ${Math.round(displayBrightness * 100)}%` : null, resolution].filter(Boolean).join(' · ') || '—'}</small></article>
           <article className="status-card"><span className="status-card__label">GPU</span><strong className="status-card__value">{gpu?.usage_percent != null ? `${number(gpu.usage_percent)}%` : tr('不可用')}</strong><small>{[gpu?.model, gpu?.temperature_c != null ? `${number(gpu.temperature_c, 1)}°C` : null, gpu?.memory_used_bytes != null ? `${tr('显存')} ${bytes(gpu.memory_used_bytes)}` : null].filter(Boolean).join(' · ') || tr('公开接口不可用')}</small></article>
           <article className="status-card"><span className="status-card__label">{tr('风扇')}</span><strong className="status-card__value">{fanText}</strong><small>{fan?.average_rpm != null ? `${tr('平均')} ${number(fan.average_rpm)} RPM` : tr('公开系统数据')}</small></article>
           <article className="status-card status-card--unavailable"><span className="status-card__label">{tr('私有 AirPods 控制')}</span><strong className="status-card__value">{tr('不可用')}</strong><small>{airpodsHelperReady ? `${tr('协议助手已就绪')} · ${tr('未检测到 AirPods')}` : tr('私有接口未接入')}</small></article>
         </div>
       </section>

      <section className="status-dock__section" aria-labelledby="dock-groups-title">
        <div className="status-dock__section-title"><h3 id="dock-groups-title">{tr('Oink Dock 分组')}</h3><span>{groups.length} 个</span></div>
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
    </div>
  </section>;
}
