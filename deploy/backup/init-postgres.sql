-- Only executed on the first start of the private PostgreSQL volume.
\getenv application_password HOPTERM_DB_PASSWORD
CREATE ROLE hopterm LOGIN PASSWORD :'application_password';
CREATE DATABASE hopterm OWNER hopterm;
