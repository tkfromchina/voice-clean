import React from "react";

interface IconProps {
  size?: number;
  className?: string;
}

const baseProps = (size: number) => ({
  width: size,
  height: size,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 1.75,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true as const,
});

export const MicIcon: React.FC<IconProps> = ({ size = 16, className }) => (
  <svg {...baseProps(size)} className={className}>
    <rect x="9" y="2.5" width="6" height="11" rx="3" />
    <path d="M5 10.5a7 7 0 0 0 14 0" />
    <path d="M12 17.5v4" />
    <path d="M9 21.5h6" />
  </svg>
);

export const MicOffIcon: React.FC<IconProps> = ({ size = 16, className }) => (
  <svg {...baseProps(size)} className={className}>
    <path d="M9 5.5a3 3 0 0 1 6 0v5" />
    <path d="M15 14a3 3 0 0 1-5.12 2.12" />
    <path d="M5 10.5a7 7 0 0 0 11.17 5.62" />
    <path d="M12 17.5v4" />
    <path d="M3 3l18 18" />
  </svg>
);

export const HeadphonesIcon: React.FC<IconProps> = ({ size = 16, className }) => (
  <svg {...baseProps(size)} className={className}>
    <path d="M4 13a8 8 0 0 1 16 0" />
    <rect x="3" y="13" width="4" height="7" rx="1.5" />
    <rect x="17" y="13" width="4" height="7" rx="1.5" />
  </svg>
);

export const SlidersIcon: React.FC<IconProps> = ({ size = 16, className }) => (
  <svg {...baseProps(size)} className={className}>
    <path d="M4 6h16" />
    <circle cx="9" cy="6" r="2" fill="var(--bg-cell)" />
    <path d="M4 12h16" />
    <circle cx="15" cy="12" r="2" fill="var(--bg-cell)" />
    <path d="M4 18h16" />
    <circle cx="11" cy="18" r="2" fill="var(--bg-cell)" />
  </svg>
);

export const WaveformIcon: React.FC<IconProps> = ({ size = 16, className }) => (
  <svg {...baseProps(size)} className={className}>
    <path d="M4 10v4" />
    <path d="M8 7v10" />
    <path d="M12 4v16" />
    <path d="M16 7v10" />
    <path d="M20 10v4" />
  </svg>
);

export const RefreshIcon: React.FC<IconProps> = ({ size = 14, className }) => (
  <svg {...baseProps(size)} className={className}>
    <path d="M20 12a8 8 0 1 1-2.34-5.66" />
    <path d="M20 4v5h-5" />
  </svg>
);

export const ChevronIcon: React.FC<IconProps & { open?: boolean }> = ({
  size = 15,
  open = false,
  className,
}) => (
  <svg
    {...baseProps(size)}
    className={className}
    style={{
      transform: open ? "rotate(90deg)" : "rotate(0deg)",
      transition: "transform 0.25s var(--ease-sheet)",
    }}
  >
    <path d="M9 6l6 6-6 6" />
  </svg>
);

export const ArrowDownCircleIcon: React.FC<IconProps> = ({ size = 15, className }) => (
  <svg {...baseProps(size)} className={className}>
    <circle cx="12" cy="12" r="9" />
    <path d="M12 8v8" />
    <path d="M8.5 12.5L12 16l3.5-3.5" />
  </svg>
);

export const PlayIcon: React.FC<IconProps> = ({ size = 14, className }) => (
  <svg {...baseProps(size)} className={className}>
    <polygon points="7,5 19,12 7,19" fill="currentColor" stroke="none" />
  </svg>
);

export const StopIcon: React.FC<IconProps> = ({ size = 14, className }) => (
  <svg {...baseProps(size)} className={className}>
    <rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor" stroke="none" />
  </svg>
);

export const RecordDotIcon: React.FC<IconProps> = ({ size = 14, className }) => (
  <svg {...baseProps(size)} className={className}>
    <circle cx="12" cy="12" r="8" />
    <circle cx="12" cy="12" r="3.5" fill="currentColor" stroke="none" />
  </svg>
);

export const FolderIcon: React.FC<IconProps> = ({ size = 14, className }) => (
  <svg {...baseProps(size)} className={className}>
    <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
  </svg>
);

export const PlusIcon: React.FC<IconProps> = ({ size = 14, className }) => (
  <svg {...baseProps(size)} className={className}>
    <path d="M12 5v14" />
    <path d="M5 12h14" />
  </svg>
);
