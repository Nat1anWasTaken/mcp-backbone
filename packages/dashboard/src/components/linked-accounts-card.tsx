import type { ReactNode } from "react"
import { toast } from "sonner"

import { useDashboardConfig } from "../config"
import { useDeleteLink, useLinks } from "../hooks/use-links"
import type { KeyedLink, LinkState } from "../lib/api"
import { ErrorAlert } from "./error-alert"
import { RelativeTime } from "./relative-time"
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  AlertDialogTrigger,
} from "./ui/alert-dialog"
import { Badge } from "./ui/badge"
import { Button } from "./ui/button"
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "./ui/card"
import { Skeleton } from "./ui/skeleton"
import { Table, TableBody, TableCell, TableRow } from "./ui/table"

const STATES: Record<
  LinkState,
  { label: string; variant: "secondary" | "outline" | "destructive" }
> = {
  ok: { label: "Working", variant: "secondary" },
  renewing: { label: "Renewing", variant: "outline" },
  needs_relink: { label: "Sign in again", variant: "destructive" },
}

/** The user's links (`GET /api/links`), each with a way to disconnect it.
 * The overview shows it when the config sets `links`. */
export function LinkedAccountsCard() {
  const config = useDashboardConfig()
  return (
    <Card>
      <CardHeader>
        <CardTitle>Linked accounts</CardTitle>
        <CardDescription>
          The {config.name} accounts your agents work with.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <LinkedAccounts />
      </CardContent>
    </Card>
  )
}

function LinkedAccounts() {
  const links = useLinks()

  if (links.isPending) {
    return <Skeleton className="h-16 w-full" />
  }
  if (links.isError) {
    return <ErrorAlert title="Couldn't load accounts" error={links.error} />
  }
  if (links.data.length === 0) {
    return (
      <p className="text-sm text-muted-foreground">No account is linked.</p>
    )
  }
  return (
    <Table>
      <TableBody>
        {links.data.map((link) => (
          <LinkRow key={link.key} link={link} />
        ))}
      </TableBody>
    </Table>
  )
}

function LinkRow({ link }: { link: KeyedLink }) {
  const config = useDashboardConfig()
  const label = config.links?.label?.(link) ?? (link.key || config.name)
  const state = STATES[link.status]

  return (
    <TableRow>
      <TableCell className="whitespace-normal">
        <div className="font-medium">{label}</div>
        {link.status === "needs_relink" && link.last_error ? (
          <div className="text-xs text-muted-foreground">{link.last_error}</div>
        ) : (
          <div className="text-xs text-muted-foreground">
            Linked <RelativeTime value={link.created_at} />
          </div>
        )}
      </TableCell>
      <TableCell>
        <Badge variant={state.variant}>{state.label}</Badge>
      </TableCell>
      <TableCell className="text-right">
        {/* `DELETE /api/links/{key}` can't name the empty key. */}
        {link.key && <DisconnectLinkButton link={link} label={label} />}
      </TableCell>
    </TableRow>
  )
}

function DisconnectLinkButton({
  link,
  label,
}: {
  link: KeyedLink
  label: ReactNode
}) {
  const config = useDashboardConfig()
  const deleteLink = useDeleteLink()

  function disconnect() {
    deleteLink.mutate(link.key, {
      onSuccess: () => toast.success("Disconnected"),
      onError: (error) => toast.error(error.message),
    })
  }

  return (
    <AlertDialog>
      <AlertDialogTrigger render={<Button variant="outline" size="sm" />}>
        Disconnect
      </AlertDialogTrigger>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>Disconnect {label}?</AlertDialogTitle>
          <AlertDialogDescription>
            Agents can't use this {config.name} account until you link it again.
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>Cancel</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            disabled={deleteLink.isPending}
            onClick={disconnect}
          >
            Disconnect
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
