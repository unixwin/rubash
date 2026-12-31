x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    (
      (
        for i in 1 2 3; do
          {
            read -r v
            [[ -n $x ]] && {
              x+=z
              printf '<%s>\n' "61:$x:$1:$#"
              false
            } || echo "fallback:$?"
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          if (( i == 2 )); then break; fi
          echo "iter:$?:$i"
        done
        exit "$?"
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    return 0
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer "$x" b
