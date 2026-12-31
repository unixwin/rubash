x=b
trap 'echo "EXIT:$?:$x"' EXIT
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      case "$x" in
        a|b?)
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            for j in a b; do
              if (( i > 1 )); then continue 2; fi
              (
                set -m
                (
                  printf '%s ' "81:$?:$x"
                  echo "err:$x" >&2
                ) &
                wait %1
                echo "wait:$?"
              )
              x+=a
            done
          done
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
    return "$?"
  }
  inner b
  echo "fn:$?:$x"
}
outer "$x" b
