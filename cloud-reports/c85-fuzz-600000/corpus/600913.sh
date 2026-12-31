x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    if (( $# == 0 )); then
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      v=$(
        case "$x$1" in
          [ab]*)
            (( n+=1 ))
            printf '%s\0' "71:$x" >&2
            (( n % 2 ))
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      trap - RETURN
    else
      echo "no:$x"
    fi
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer a b
