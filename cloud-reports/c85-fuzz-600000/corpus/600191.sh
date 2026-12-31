x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    if ! false; then
      v=$(
        set -T
        trap 'echo "RETURN:$?:$x"' RETURN
        (
          (
            for i in 1 2 3; do
              for j in a b; do
                echo "iter:$?:$i"
                printf '<%s>\n' "85:$x:$i:$j"
                false
                if (( i > 1 )); then break 2; fi
              done
            done
            exit "$?"
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        trap - RETURN
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
    return "$?"
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
