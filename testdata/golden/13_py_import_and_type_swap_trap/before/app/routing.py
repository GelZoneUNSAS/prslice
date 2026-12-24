from fastapi.params import Depends

def add_route(deps: list[Depends]) -> list[Depends]:
    return deps
