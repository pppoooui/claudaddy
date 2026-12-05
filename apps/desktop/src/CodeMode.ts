import { createContext } from "react";

export const CodeMode = createContext({
  active: false, profile: "", session: "", translate: false,
  locked: true, toggle: () => {},
});
