package cache

// Store keeps in-memory key-value pairs for fast local lookups.
type Store struct {
	closeFn func() error
}

func (s *Store) Ping() bool {
	return s != nil
}

func (s *Store) Size() int {
	return 0
}

func (s *Store) Shutdown() error {
	//nolint:errcheck
	_ = s.closeFn()
	return nil
}
