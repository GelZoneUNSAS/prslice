package cache

// Store keeps key-value pairs.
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
	if err := s.closeFn(); err != nil {
		return err
	}
	return nil
}
