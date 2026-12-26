import { BusinessServicesSection } from "@/components/BusinessServices";
import { ReportSchedulesSection } from "@/components/ReportSchedules";
import { ReportsPage } from "@/components/Reports";
import { pageMetadata } from "@/lib/pageTitle";

export const metadata = pageMetadata("reports");

export default function Page() {
  return (
    <ReportsPage>
      <BusinessServicesSection />
      <ReportSchedulesSection />
    </ReportsPage>
  );
}
