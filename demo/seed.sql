-- A made-up history for the demo: a few commands from the last weeks, put
-- into a history that ctrlrsearch has just created. `ago` is in seconds.
DELETE FROM history;

WITH seed(ago, cwd, command) AS (VALUES
    (     95, 'code/shop', 'git push origin main'),
    (    260, 'code/shop', 'git commit -m "checkout: retry failed payments"'),
    (    840, 'code/shop', 'cargo test --release'),
    (   2700, 'code/shop', 'docker compose up -d'),
    (   7300, 'code/shop', 'docker compose logs -f api'),
    (  11000, 'code/infra', 'kubectl get pods -n staging'),
    (  11200, 'code/infra', 'kubectl logs -f deploy/api -n staging'),
    (  19000, 'code/infra', 'terraform plan -out=tfplan'),
    (  30000, 'code/shop', 'rg -n "TODO" src/'),
    (  90000, '', 'ssh deploy@staging.example.com'),
    ( 100000, 'code/shop', 'curl -s https://api.example.com/health | jq .status'),
    ( 180000, '', 'date -u +%Y-%m-%dT%H:%M:%SZ'),
    ( 200000, 'code/shop', 'psql shop_dev -c "select count(*) from orders"'),
    ( 350000, 'Downloads', 'tar -xzf release-1.4.2.tar.gz'),
    ( 520000, 'code/shop', 'git rebase -i HEAD~3'),
    ( 610000, 'code/infra', 'kubectl rollout restart deploy/api -n staging'),
    ( 900000, 'Movies', 'ffmpeg -i demo.mov -vf "fps=12,scale=900:-1" demo.gif'),
    (1300000, '', 'brew upgrade'),
    (1900000, 'code/shop', 'cargo add serde --features derive'),
    (2600000, 'code/shop', 'git log --oneline --graph -20'),
    (4000000, '', 'find . -name "*.log" -mtime +30 -delete'),
    (7000000, 'code/infra', 'openssl x509 -in cert.pem -noout -enddate')
)
INSERT INTO history
SELECT
    printf('%032x', row_number() OVER ()),
    (unixepoch() - ago) * 1000000000,
    1500000000,
    0,
    command,
    rtrim('/tmp/ctrlrsearch-demo/' || cwd, '/'),
    'demo',
    'laptop:me'
FROM seed;
