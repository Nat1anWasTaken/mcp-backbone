import {
  ActivityIcon,
  BotIcon,
  HouseIcon,
  InboxIcon,
  PlugIcon,
} from "lucide-react"
import { matchPath, NavLink, useLocation } from "react-router"

import { useDashboardConfig, type NavItem } from "../config"
import { useFeatures } from "../hooks/use-meta"
import { useOutboxCount } from "../hooks/use-tool-calls"
import { NavUser } from "./nav-user"
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuBadge,
  SidebarMenuButton,
  SidebarMenuItem,
} from "./ui/sidebar"

function OutboxBadge() {
  const count = useOutboxCount()
  return count ? <SidebarMenuBadge>{count}</SidebarMenuBadge> : null
}

export function AppSidebar() {
  const config = useDashboardConfig()
  const features = useFeatures()
  const { pathname } = useLocation()

  const items: NavItem[] = [
    { to: "/", label: "Overview", icon: HouseIcon, end: true },
    { to: "/sessions", label: config.copy.sessions, icon: BotIcon },
    ...(features.outbox
      ? [
          {
            to: "/outbox",
            label: "Outbox",
            icon: InboxIcon,
            badge: OutboxBadge,
          },
        ]
      : []),
    { to: "/activity", label: "Activity", icon: ActivityIcon },
    ...(config.nav ?? []),
    { to: "/connect", label: "Connect", icon: PlugIcon },
  ]

  return (
    <Sidebar>
      <SidebarHeader>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton size="lg" render={<NavLink to="/" />}>
              {config.logo && (
                <img
                  src={config.logo}
                  alt=""
                  className={config.logoClassName ?? "size-8 rounded-md"}
                />
              )}
              <span className="font-semibold">{config.name} MCP</span>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarHeader>
      <SidebarContent>
        <SidebarGroup>
          <SidebarGroupContent>
            <SidebarMenu>
              {items.map(
                ({ to, label, icon: Icon, end = false, badge: Badge }) => (
                  <SidebarMenuItem key={to}>
                    <SidebarMenuButton
                      isActive={matchPath({ path: to, end }, pathname) !== null}
                      render={<NavLink to={to} end={end} />}
                    >
                      <Icon />
                      <span>{label}</span>
                    </SidebarMenuButton>
                    {Badge && <Badge />}
                  </SidebarMenuItem>
                )
              )}
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>
      </SidebarContent>
      <SidebarFooter>
        <NavUser />
      </SidebarFooter>
    </Sidebar>
  )
}
