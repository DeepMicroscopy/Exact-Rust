import { createContext, useCallback, useContext, useEffect, useState, type ReactNode } from "react";
import { api, ApiError, setCsrfToken } from "../api/client";
import type { User } from "../api/types";
import { passkeyAssertion } from "./webauthn";

interface Auth {
  user: User | null;
  loading: boolean;
  login(username: string, password: string): Promise<void>;
  /** sign in with a passkey (of the named account, or any that the device offers) */
  loginWithPasskey(username?: string): Promise<void>;
  logout(): Promise<void>;
  /** set while a site admin is looking at EXACT as another user */
  impersonator: { id: number; username: string } | null;
  /** switch to another account (site admins); the page is loaded again so that nothing of this account stays */
  impersonate(userId: number): Promise<void>;
  stopImpersonating(): Promise<void>;
}

const Ctx = createContext<Auth | null>(null);

export function AuthProvider({ children }: { children: ReactNode }) {
  const [user, setUser] = useState<User | null>(null);
  const [loading, setLoading] = useState(true);
  const [impersonator, setImpersonator] = useState<{ id: number; username: string } | null>(null);

  useEffect(() => {
    api<User & { csrf_token: string; impersonating_real_user_id?: number | null; impersonating_real_username?: string | null }>("/api/v2/auth/me")
      .then((me) => {
        setCsrfToken(me.csrf_token);
        setUser(me);
        setImpersonator(me.impersonating_real_user_id != null ? { id: me.impersonating_real_user_id, username: me.impersonating_real_username ?? "" } : null);
      })
      .catch((e) => {
        if (!(e instanceof ApiError) || (e.status !== 401 && e.status !== 403)) console.error(e);
      })
      .finally(() => setLoading(false));
  }, []);

  const login = useCallback(async (username: string, password: string) => {
    const r = await api<{ user: User; csrf_token: string }>("/api/v2/auth/login", { json: { username, password } });
    setCsrfToken(r.csrf_token);
    setUser(r.user);
  }, []);

  const loginWithPasskey = useCallback(async (username?: string) => {
    const r = await passkeyAssertion<{ user: User; csrf_token: string }>(username);
    setCsrfToken(r.csrf_token);
    setUser(r.user);
  }, []);

  const logout = useCallback(async () => {
    await api("/api/v2/auth/logout", { method: "POST" }).catch(() => undefined);
    setCsrfToken(null);
    setUser(null);
  }, []);

  const impersonate = useCallback(async (userId: number) => {
    await api(`/api/v2/admin/users/${userId}/impersonate`, { method: "POST" });
    window.location.assign("/");
  }, []);
  const stopImpersonating = useCallback(async () => {
    await api("/api/v2/auth/stop-impersonating", { method: "POST" });
    window.location.assign("/admin");
  }, []);

  return <Ctx.Provider value={{ user, loading, login, loginWithPasskey, logout, impersonator, impersonate, stopImpersonating }}>{children}</Ctx.Provider>;
}

export function useAuth(): Auth {
  const v = useContext(Ctx);
  if (!v) throw new Error("AuthProvider missing");
  return v;
}
