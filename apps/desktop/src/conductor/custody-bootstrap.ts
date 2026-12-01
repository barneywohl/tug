import { installStorageCustody } from "./custody-storage";

if (typeof window !== "undefined" && typeof Storage !== "undefined") {
  installStorageCustody(Storage.prototype, [() => localStorage, () => sessionStorage]);
}
