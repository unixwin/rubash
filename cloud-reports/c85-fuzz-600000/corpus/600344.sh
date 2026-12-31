x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    if ! false; then
      (
        set -m
        (
          for ((i=1;i<=2;i++)); do
            if [[ $x = b* ]]; then continue; fi
            {
              read -r v
              set -o pipefail
              {
                printf '%s\n' "62:$x"
                false
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            cat out
            echo "iter:$?:$i"
          done
          exit "$?"
        ) &
        wait %1
        echo "wait:$?"
      )
    else
      echo "no:$x"
    fi
    return "$?"
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
