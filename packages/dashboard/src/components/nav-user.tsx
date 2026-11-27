import { ChevronsUpDownIcon, LogOutIcon } from "lucide-react"
import { toast } from "sonner"

import { Avatar, AvatarFallback, AvatarImage } from "./ui/avatar"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "./ui/dropdown-menu"
import { SidebarMenu, SidebarMenuButton, SidebarMenuItem } from "./ui/sidebar"
import { useDashboardConfig } from "../config"
import { useLogout, useMe } from "../hooks/use-me"
import { initials } from "../lib/format"
import type { User } from "../lib/api"

/** How the sidebar shows a user unless the service says otherwise. */
export function defaultUserDisplay(user: User) {
  return {
    name: user.name ?? user.login ?? user.email ?? "Signed in",
    secondary: user.login ? `@${user.login}` : user.email,
    avatarUrl: user.avatar_url,
  }
}

export function NavUser() {
  const config = useDashboardConfig()
  const user = useMe().data?.user
  const logout = useLogout()

  if (!user) {
    return null
  }
  const shown = (config.userDisplay ?? defaultUserDisplay)(user)

  return (
    <SidebarMenu>
      <SidebarMenuItem>
        <DropdownMenu>
          <DropdownMenuTrigger render={<SidebarMenuButton size="lg" />}>
            <Avatar>
              {shown.avatarUrl && <AvatarImage src={shown.avatarUrl} alt="" />}
              <AvatarFallback>{initials(shown.name)}</AvatarFallback>
            </Avatar>
            <div className="min-w-0 flex flex-1 flex-col">
              <span className="truncate">{shown.name}</span>
              {shown.secondary && (
                <span className="text-xs truncate text-muted-foreground">
                  {shown.secondary}
                </span>
              )}
            </div>
            <ChevronsUpDownIcon />
          </DropdownMenuTrigger>
          <DropdownMenuContent side="top" align="start">
            <DropdownMenuItem
              disabled={logout.isPending}
              onClick={() =>
                logout.mutate(undefined, {
                  onError: (error) => toast.error(error.message),
                })
              }
            >
              <LogOutIcon />
              Sign out
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </SidebarMenuItem>
    </SidebarMenu>
  )
}
