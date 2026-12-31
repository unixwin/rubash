x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      [ab]*)
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        (
          set -m
          (
            {
              printf '%s\0' "85:$x"
              false
            } 2>&1 >out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            exit 0
          ) &
          wait "$!"
          echo "wait:$?"
        )
        trap - DEBUG
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer "$x" b
