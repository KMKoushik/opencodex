import { useState } from 'react';
import { SegmentedControl } from '../../components/ui/segmented-control';
import { UsageLimitsView } from './usage-limits';
import { UsageOverview } from './usage-overview';
import './usage.css';

type Tab = 'overview' | 'limits';
const tabs: { value: Tab; label: string }[] = [
  { value: 'limits', label: 'Limits' },
  { value: 'overview', label: 'Overview' },
];

export function UsagePage({ connected }: { connected: boolean }) {
  const [tab, setTab] = useState<Tab>('limits');
  return (
    <>
      <header className="usage-header">
        <h1>Usage</h1>
        <SegmentedControl label="Usage view" value={tab} options={tabs} onChange={setTab} />
      </header>
      {tab === 'limits' ? (
        <UsageLimitsView connected={connected} />
      ) : (
        <UsageOverview connected={connected} />
      )}
    </>
  );
}
