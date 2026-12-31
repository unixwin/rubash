x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      (
        set -m
        (
          case "$x" in
            [ab]*)
              set -E
              trap 'echo "ERR:$?:$x"' ERR
              x+=z
              printf '%s\0' "90:$?:$x" >&2
              [[ $x = a* ]]
              trap - ERR
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          exit 3
        ) &
        wait %1
        echo "wait:$?"
      )
    } &>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    return "$?"
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer a b
