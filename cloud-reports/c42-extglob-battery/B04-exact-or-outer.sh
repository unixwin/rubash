shopt -s extglob
for v in sea sky sand skysea s
do
    case $v in
        @(sky|sea)|sand) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
