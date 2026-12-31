x=ab
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      [ab]*)
        i=0
        while (( i < 2 )); do
          (( ++i ))
          echo "iter:$?:$i"
          {
            read -r v
            (
              set -m
              (
                x+=z
                printf '<%s>\n' "20:$x:$i:$j"
                false
                exit 3
              ) &
              wait %1
              echo "wait:$?"
            )
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          cat out
          if (( i == 2 )); then continue; fi
        done
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    return 3
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
exit "$?"
