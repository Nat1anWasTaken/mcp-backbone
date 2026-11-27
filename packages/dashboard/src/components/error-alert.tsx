import { CircleAlertIcon } from "lucide-react"

import { Alert, AlertDescription, AlertTitle } from "./ui/alert"

type ErrorAlertProps = {
  title?: string
  error: Error
}

export function ErrorAlert({
  title = "Something went wrong",
  error,
}: ErrorAlertProps) {
  return (
    <Alert variant="destructive">
      <CircleAlertIcon />
      <AlertTitle>{title}</AlertTitle>
      <AlertDescription>{error.message}</AlertDescription>
    </Alert>
  )
}
