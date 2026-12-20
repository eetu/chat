import { useTheme } from "@emotion/react";

import { settleConfirm, useConfirm } from "../confirm";
import Modal from "./Modal";

/** Renders `askConfirm` requests. Mounted once, in `Root`. */
const ConfirmHost = () => {
  const theme = useTheme();
  const request = useConfirm();
  if (!request) return null;

  const button = {
    ...theme.typography.body2,
    fontFamily: theme.fonts.heading,
    padding: "6px 14px",
    borderRadius: 4,
    cursor: "pointer",
  };
  const fill = request.destructive ? theme.colors.error : theme.colors.activity.on;
  return (
    <Modal
      title={request.title}
      onClose={() => settleConfirm(false)}
      onConfirm={() => settleConfirm(true)}
      footer={
        <>
          <button
            type="button"
            onClick={() => settleConfirm(false)}
            css={{
              ...button,
              border: `1px solid ${theme.colors.border}`,
              background: "transparent",
              color: theme.colors.text.main,
              "&:hover": { background: theme.colors.background.light },
            }}
          >
            cancel
          </button>
          <button
            type="button"
            onClick={() => settleConfirm(true)}
            css={{
              ...button,
              border: `1px solid ${fill}`,
              background: fill,
              color: theme.colors.onAccent,
            }}
          >
            {request.confirmLabel}
          </button>
        </>
      }
    >
      {request.body && <p css={{ margin: 0, color: theme.colors.text.muted }}>{request.body}</p>}
    </Modal>
  );
};

export default ConfirmHost;
