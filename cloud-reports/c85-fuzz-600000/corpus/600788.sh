x=by
outer() {
  local x=$1
  inner() {
    local -i n=$#
    trap 'echo "EXIT:$?:$x"' EXIT
    case "$x" in
      a*|b*)
        v=$(
          {
            (( n+=1 ))
            printf '%s\0' "91:$x:$1:$#" >&2
            (exit 3)
          } >>out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        )
        echo "sub:$?:$v"
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
