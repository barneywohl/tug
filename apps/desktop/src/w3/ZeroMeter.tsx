import { useState } from 'react';
import { useVisiblePoll } from '../lib/use-visible-poll';
import { invoke } from '@tauri-apps/api/core';
import { zeroMeterEnabled } from '../lib/start-here-flags';
import { machineWords, thisMac } from '../lib/platform-word';

type Meter = { sentBytes: number | null; requests: number | null; chatRequests?: number | null };

/** What the line under a local chat says (fable-app-walk P1-5). Only requests that can carry this chat's words
 * count against "left your Mac"; catalog checks, file checks and downloads are named as background calls. */
export function zeroMeterLines(meter: Meter | null): { main: string; background: string | null } | null {
  if (!meter || meter.requests == null) return null;
  const chat = meter.chatRequests;
  if (chat == null) return null;
  const background = meter.requests - chat;
  const bg = background > 0 ? `${background} catalog and download ${background === 1 ? "check" : "checks"} ran in the background.` : null;
  if (chat === 0) return { main: machineWords("Nothing from this chat left this Mac."), background: bg };
  return { main: `This chat sent ${chat} ${chat === 1 ? "request" : "requests"} off ${thisMac()}.`, background: bg };
}
export function ZeroMeter({ chatId, hasReply }: { chatId: string | null; hasReply: boolean }) {
  const enabled = zeroMeterEnabled();
  const [reading, setReading] = useState<{ id: string; meter: Meter } | null>(null);
  useVisiblePoll(async current => {
    if (!chatId) return;
    try {
      const meter = await invoke<Meter>('chat_egress', { chatId });
      if (current()) setReading({ id: chatId, meter });
    } catch { if (current()) setReading(null); }
  }, 1000, enabled && !!chatId && hasReply, chatId);
  if (!enabled || !hasReply || !chatId) return null;
  const meter = reading?.id === chatId ? reading.meter : null;
  const lines = zeroMeterLines(meter);
  // An unreadable log says nothing rather than "measurement unavailable".
  if (!lines) return null;
  return <div className="quiet zero-meter" data-testid="zero-meter">
    <p>{lines.main}{lines.background ? ` ${lines.background}` : ''}</p>
    <small>From the app’s request log, since the first message.</small>
  </div>;
}
