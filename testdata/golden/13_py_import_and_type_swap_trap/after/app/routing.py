from fastapi.params import Dependency

def add_route(deps: list[Dependency]) -> list[Dependency]:
    return deps
