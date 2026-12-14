import React, { useId } from "react";

interface InfoTipProps {
  text: string;
  align?: "left" | "center" | "right";
}

/**
 * Restrained Apple HIG info badge that reveals explanatory copy on hover or keyboard focus.
 */
export const InfoTip: React.FC<InfoTipProps> = ({ text, align = "left" }) => {
  const tipId = useId();
  return (
    <span className={`vc-tip vc-tip--${align}`}>
      <button
        type="button"
        className="vc-tip-trigger"
        aria-label={text}
        aria-describedby={tipId}
      >
        <svg
          width={13}
          height={13}
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth={1.9}
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <circle cx="12" cy="12" r="9.5" />
          <path d="M12 11v5" />
          <circle cx="12" cy="7.5" r="0.75" fill="currentColor" stroke="none" />
        </svg>
      </button>
      <span id={tipId} role="tooltip" className="vc-tip-bubble">
        {text}
      </span>
    </span>
  );
};
