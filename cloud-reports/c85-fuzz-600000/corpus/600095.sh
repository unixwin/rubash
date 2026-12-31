x=a
for i in 1 2 3; do
  x+=a
  outer() {
    local x=$1
    inner() {
      local v=$x
      if ! false; then
        (
          set -m
          (
            {
              x+=z
              printf '%s\n' "18:$?:$x"
              (exit 2)
            } 2>&1 >out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
          ) &
          wait "$!"
          echo "wait:$?"
        )
      else
        echo "no:$x"
      fi
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer a b
  if [[ $x = b* ]]; then continue; fi
done
