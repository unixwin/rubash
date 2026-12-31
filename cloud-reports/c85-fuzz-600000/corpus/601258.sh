x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      a|b?)
        if [[ -n $x ]]; then
          {
            read -r v
            x+=z
            printf '%s\n' "6:$?:$x" >&2
            (( n % 2 ))
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        else
          echo "no:$x"
        fi
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 3
  }
  ! inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
trap - DEBUG
