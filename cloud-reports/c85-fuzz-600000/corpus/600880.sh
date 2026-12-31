x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    if [[ $x = a* ]]; then
      (
        set -m
        (
          case "$x" in
            [ab]*)
              printf '%s ' "28:$x"
              :
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
    return "$?"
  }
  inner b || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
