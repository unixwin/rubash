x=b
trap 'echo "RETURN:$?:$x"' RETURN
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      (
        for i in 1 2 3; do
          if (( i > 1 )); then continue; fi
          {
            read -r v
            if ! false; then
              printf '<%s>\n' "40:$x"
              [[ $x = a* ]]
            else
              echo "no:$x"
            fi
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          cat out
          echo "iter:$?:$i"
        done
      ) &
      wait
      echo "wait:$?"
    )
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer bx
trap - RETURN
