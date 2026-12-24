import { useId } from 'react';
import './ai-segments.css';

export function Segments<T extends string>({
  label,
  choices,
  value,
  onChange,
  compact = false,
  disabled = false,
}: {
  label: string;
  choices: readonly (readonly [T, string])[];
  value: T;
  onChange: (value: T) => void;
  compact?: boolean;
  disabled?: boolean;
}) {
  const name = useId();
  return (
    <div
      role="radiogroup"
      aria-label={label}
      className={'ai-segments' + (compact ? ' ai-modes' : '')}
    >
      {choices.map(([id, text]) => (
        <label key={id}>
          <input
            type="radio"
            name={name}
            value={id}
            checked={value === id}
            disabled={disabled}
            onChange={() => onChange(id)}
          />
          <span>{text}</span>
        </label>
      ))}
    </div>
  );
}
