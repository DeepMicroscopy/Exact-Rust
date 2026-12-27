export interface SettingField {
  key: string;
  type: "boolean" | "number" | "string" | "select" | "color" | "table" | "column";
  label: string;
  help?: string;
  default?: unknown;
  min?: number;
  max?: number;
  step?: number;
  options?: { value: string; label: string }[];
  /** for a column: the key of the table setting it belongs to */
  table?: string;
}

export interface Surface {
  id: string;
  kind: "panel";
  title: string;
  width: number;
  height: number;
}

export interface Manifest {
  key: string;
  name: string;
  version: string;
  description: string;
  permissions: string[];
  surfaces: Surface[];
  settings: SettingField[];
  when?: { min_frames?: number };
}

export interface UiPlugin {
  id: number;
  team: number;
  key: string;
  name: string;
  version: string;
  description: string;
  manifest: Manifest;
  sha256: string;
  enabled: boolean;
  team_settings: Record<string, unknown>;
  user_enabled: boolean;
  user_settings: Record<string, unknown>;
  settings: Record<string, unknown>;
  consented: boolean;
  can_admin: boolean;
}

export interface PluginList {
  enabled: boolean;
  team?: number;
  plugins: UiPlugin[];
}

export const PERMISSION_TEXT: Record<string, string> = {
  "tables.read": "read the tables of the image set (spreadsheets such as measurements or motion data)",
  "viewer.control": "move the viewer to another frame",
};
