shopt -s extglob
: >r2.bin >r1.bin >t1.bin >r3.bin >y2.bin
set -- {t,r}@(1|2).bin
printf '%s\n' "$#"
printf '<%s>\n' "$@"
