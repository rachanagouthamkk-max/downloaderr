import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import { Header } from "../components/Header";
import { SignInPanel } from "../components/SignInPanel";
import { store } from "../state/store";

const mocked = vi.mocked(invoke);
const network = { online: true, google: true, onedrive: true, checkedAt: 0 } as never;

const EMPTY_SETUP = {
  googleClientId: null,
  googleClientSecretSaved: false,
  googleApiKeySaved: false,
  microsoftClientId: null,
  microsoftTenant: null,
};

describe("Sign in", () => {
  beforeEach(() => {
    mocked.mockReset();
    store.set({ accounts: [], credentials: { google: false, googlePublicLinks: false, microsoft: false } });
  });

  it("shows a Sign in button in the header until an account is connected", () => {
    const onOpen = vi.fn();
    const { rerender } = render(
      <Header network={network} theme="light" onThemeChange={() => {}} onOpenSettings={() => {}} onOpenSignIn={onOpen} accountCount={0} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect(onOpen).toHaveBeenCalled();
    rerender(
      <Header network={network} theme="light" onThemeChange={() => {}} onOpenSettings={() => {}} onOpenSignIn={onOpen} accountCount={2} />,
    );
    expect(screen.getByText("2 accounts")).toBeInTheDocument();
  });

  it("asks for the app keys when sign-in isn't set up, then offers Sign in with Google", async () => {
    mocked.mockImplementation(async (cmd: string) => {
      if (cmd === "credential_setup") return EMPTY_SETUP;
      if (cmd === "save_credentials") return { google: true, googlePublicLinks: false, microsoft: false };
      return undefined;
    });
    render(<SignInPanel onClose={() => {}} />);
    expect(screen.queryByRole("button", { name: "Sign in with Google" })).not.toBeInTheDocument();

    const save = screen.getAllByRole("button", { name: /Save and turn on sign-in/ })[0];
    expect(save).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Client ID"), {
      target: { value: "123-abc.apps.googleusercontent.com" },
    });
    fireEvent.change(screen.getByLabelText("Client secret"), { target: { value: "GOCSPX-x" } });
    expect(save).toBeEnabled();
    fireEvent.click(save);

    await waitFor(() =>
      expect(mocked).toHaveBeenCalledWith("save_credentials", {
        credentials: { googleClientId: "123-abc.apps.googleusercontent.com", googleClientSecret: "GOCSPX-x" },
      }),
    );
    expect(await screen.findByRole("button", { name: "Sign in with Google" })).toBeInTheDocument();
  });

  it("shows the reason when the keys are rejected", async () => {
    mocked.mockImplementation(async (cmd: string) => {
      if (cmd === "credential_setup") return EMPTY_SETUP;
      if (cmd === "save_credentials")
        throw { code: "invalid_credentials", message: "The Microsoft client ID is the Application (client) ID." };
      return undefined;
    });
    render(<SignInPanel onClose={() => {}} />);
    fireEvent.change(screen.getByLabelText("Application (client) ID"), { target: { value: "nope" } });
    fireEvent.click(screen.getAllByRole("button", { name: /Save and turn on sign-in/ })[1]);
    expect(await screen.findByRole("alert")).toHaveTextContent("Application (client) ID");
  });
});
