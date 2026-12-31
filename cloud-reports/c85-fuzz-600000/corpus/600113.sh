x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x$i" in
      a|b?)
        {
          {
            read -r v
            (
              set -m
              (
                printf '%s\n' "71:$x:$v" >&2
                [[ $x = a* ]]
                exit "$?"
              ) &
              wait -f %+
              echo "wait:$?"
            )
          } &>out <<<"in-$x"
          echo "fd:$?"
          cat out
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer a b
