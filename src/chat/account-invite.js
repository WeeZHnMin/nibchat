import { invoke } from "@tauri-apps/api/core";

export function initAccountInvite({ manager, settings, accountSettings }) {
  const invite = document.querySelector("#empty-invite");
  const action = document.querySelector("#empty-invite-login");
  if (!invite || !action) return;

  const sync = (value) => {
    invite.hidden = Boolean(value);
  };

  void invoke("get_account_state")
    .then((state) => sync(state?.loggedIn))
    .catch(() => sync(true));

  window.addEventListener("nibchat:account-changed", (event) => {
    sync(event.detail?.loggedIn);
  });

  action.addEventListener("click", () => {
    manager.open(settings);
    accountSettings?.openLogin?.();
  });
}
