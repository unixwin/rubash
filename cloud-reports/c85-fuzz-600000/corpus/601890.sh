x=by
trap 'echo "DEBUG:$?:$x"' DEBUG
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      (
        set -m
        (
          for i in 1 2 3; do
            echo "iter:$?:$i"
            (( n+=1 ))
            printf '<%s>\n' "16:$x:$v"
            false
            if [[ $x = b* ]]; then continue; fi
          done
          exit 0
        ) &
        wait %1
        echo "wait:$?"
      )
    } &>out <<<"in-$x"
    echo "fd:$?"
    cat out
    return 0
  }
  inner a "$x" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer bx
trap - DEBUG
exit "$?"
