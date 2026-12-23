import debian from "../assets/os/debian.svg";
import gentoo from "../assets/os/gentoo.svg";
import nixos from "../assets/os/nixos.svg";
import tux from "../assets/os/tux.svg";

export interface OsMark {
  name: string;
  /** Its logo, where its owner lets anyone show it (see assets/os/README.md)... */
  logo?: string;
  /** ...or a short text instead. */
  short: string;
  /** The project's own site. */
  site?: string;
}

/** Systems the core tells apart (detour_core::os). */
const marks: Record<string, OsMark> = {
  almalinux: { name: "AlmaLinux", short: "Alma" },
  alpine: { name: "Alpine Linux", short: "Alp" },
  amzn: { name: "Amazon Linux", short: "Amz" },
  arch: { name: "Arch Linux", short: "Arch" },
  centos: { name: "CentOS", short: "Cent" },
  debian: { name: "Debian", short: "Deb", logo: debian, site: "https://www.debian.org/" },
  fedora: { name: "Fedora Linux", short: "Fed" },
  freebsd: { name: "FreeBSD", short: "FBSD" },
  gentoo: { name: "Gentoo Linux", short: "Gen", logo: gentoo, site: "https://www.gentoo.org/" },
  kali: { name: "Kali Linux", short: "Kali" },
  linux: { name: "Linux", short: "Lin", logo: tux },
  linuxmint: { name: "Linux Mint", short: "Mint" },
  macos: { name: "macOS", short: "mac" },
  manjaro: { name: "Manjaro Linux", short: "Mjr" },
  netbsd: { name: "NetBSD", short: "NBSD" },
  nixos: { name: "NixOS", short: "Nix", logo: nixos, site: "https://nixos.org/" },
  ol: { name: "Oracle Linux", short: "OL" },
  openbsd: { name: "OpenBSD", short: "OBSD" },
  openwrt: { name: "OpenWrt", short: "Wrt" },
  raspbian: { name: "Raspberry Pi OS", short: "RPi" },
  rhel: { name: "Red Hat Enterprise Linux", short: "RHEL" },
  rocky: { name: "Rocky Linux", short: "Rky" },
  sles: { name: "SUSE Linux Enterprise", short: "SLES" },
  suse: { name: "openSUSE", short: "SUSE" },
  ubuntu: { name: "Ubuntu", short: "Ubu" },
  windows: { name: "Windows", short: "Win" },
};

/** How a host's system is shown; none while it isn't known (or a newer core names one this window doesn't know). */
export const osMark = (os?: string): OsMark | undefined => (os && Object.hasOwn(marks, os) ? marks[os] : undefined);
