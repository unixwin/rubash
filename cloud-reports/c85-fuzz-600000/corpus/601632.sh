x=b
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
outer() {
  local x=$1
  inner() {
    local -i n=$#
    v=$(
      case "$x" in
        a*)
          x+=z
          printf '%s ' "53:$x:$i:$j"
          :
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
  }
  ! inner b
  echo "fn:$?:$x"
}
outer a b
trap - DEBUG
echo "end:$?:$x"
