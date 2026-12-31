x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    v=$(
      (
        set -m
        (
          case "$x" in
            a|b?)
              (( n+=1 ))
              printf '<%s>\n' "79:$x:$v"
              :
            ;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
          exit "$?"
        ) &
        wait -f %+
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
    return "$?"
  }
  inner b
  echo "fn:$?:$x"
}
outer "$x" b
echo "end:$?:$x"
