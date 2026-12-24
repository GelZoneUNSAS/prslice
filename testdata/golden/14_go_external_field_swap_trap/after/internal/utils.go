package internal

import "reflect"

func isPtr(v reflect.Value) bool {
	return v.Kind() == reflect.Pointer
}
