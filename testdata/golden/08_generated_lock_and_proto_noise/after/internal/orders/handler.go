package orders

func IsCancelable(status string) bool {
	return status == "pending" || status == "processing"
}
