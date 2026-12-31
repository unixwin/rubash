x=a
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      case "$x" in
        a|b?)
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            printf '%s\n' "65:$x:$v"
            :
            if [[ $x = b* ]]; then continue; fi
            x+=a
          done
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } >out 2>&1
    echo "fd:$?"
    cat out
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
trap - RETURN
