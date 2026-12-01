import { createContext, useContext, type ReactNode } from 'react';

export const WidgetConversation = createContext<string | null>(null);
export const WidgetMessage = createContext<string | null>(null);
export function NativeWidgetScope({ chatId, messageId, children }: { chatId: string; messageId: string; children: ReactNode }) {
  return <WidgetConversation.Provider value={`native:${chatId}`}><WidgetMessage.Provider value={messageId}>{children}</WidgetMessage.Provider></WidgetConversation.Provider>;
}
export function WidgetMessageScope({ id, children }: { id: string; children: ReactNode }) {
  const parent = useContext(WidgetMessage);
  return <WidgetMessage.Provider value={parent ? `${parent}/${id}` : id}>{children}</WidgetMessage.Provider>;
}
