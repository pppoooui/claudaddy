
export function LightMetric({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-xl bg-[#FAF9F6] border border-[#ECEAE3] px-3 py-2">
      <div className="text-[10px] text-[#8E8A82]">{label}</div>
      <div className="text-[13px] font-mono font-medium text-[#1F1E1D] mt-0.5">
        {value}
      </div>
    </div>
  );
}
