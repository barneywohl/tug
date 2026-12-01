import { NativeWidgetScope } from '../../just-ask/widgets/history-context';
import { memo } from "react";
import type { ChatMessage } from "../../lib/api";
import type { Citation } from "../../file-chat/api";
import { AssistantReply } from "../AssistantReply";

/** Completed messages retain their render while another message streams. */
export const ChatMessageRow = memo(function ChatMessageRow({ message, chatId, expanded, onToggle, onRetry, retryDisabled, onOpenSource }: {
  message: ChatMessage; chatId?: string; expanded: boolean; onToggle: (id: string) => void; onRetry: (id: string) => void;
  retryDisabled: boolean; onOpenSource: (citation: Citation) => void;
}) {
  if (message.role === "user") return <div className="msg-user" data-chat-message-id={message.id}><div>{message.text}</div></div>;
  return <div data-chat-message-id={message.id}><NativeWidgetScope chatId={chatId ?? message.id} messageId={message.id}><AssistantReply message={message} expanded={expanded} onToggle={() => onToggle(message.id)} onRetry={() => onRetry(message.id)} retryDisabled={retryDisabled} onOpenSource={onOpenSource}/></NativeWidgetScope></div>;
});
