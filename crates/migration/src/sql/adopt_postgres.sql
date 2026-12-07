-- Django's DDL for app 0001-0006 and social_django 0001-0010 on Postgres 16, from pg_dump -s.
CREATE TABLE app_config (
    id bigint NOT NULL,
    content text NOT NULL,
    last_used_with_version character varying(32),
    created_at timestamp with time zone NOT NULL,
    modified_at timestamp with time zone NOT NULL,
    user_id bigint NOT NULL,
    name character varying(255) NOT NULL
);
CREATE SEQUENCE app_config_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE app_config_id_seq OWNED BY app_config.id;
CREATE TABLE app_gateway (
    id bigint NOT NULL,
    host character varying(255) NOT NULL,
    port integer NOT NULL,
    enabled boolean NOT NULL,
    secure boolean NOT NULL,
    admin_port integer NOT NULL
);
CREATE SEQUENCE app_gateway_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE app_gateway_id_seq OWNED BY app_gateway.id;
CREATE TABLE app_user (
    id bigint NOT NULL,
    password character varying(128) NOT NULL,
    last_login timestamp with time zone,
    is_superuser boolean NOT NULL,
    username character varying(150) NOT NULL,
    first_name character varying(150) NOT NULL,
    last_name character varying(150) NOT NULL,
    email character varying(254) NOT NULL,
    is_staff boolean NOT NULL,
    is_active boolean NOT NULL,
    date_joined timestamp with time zone NOT NULL,
    active_version character varying(32),
    custom_connection_gateway character varying(255),
    custom_connection_gateway_token character varying(255),
    created_at timestamp with time zone NOT NULL,
    modified_at timestamp with time zone NOT NULL,
    active_config_id bigint,
    config_sync_token character varying(255) NOT NULL,
    force_pro boolean NOT NULL
);
CREATE SEQUENCE app_user_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE app_user_id_seq OWNED BY app_user.id;
CREATE TABLE social_auth_usersocialauth (
    id integer NOT NULL,
    provider character varying(32) NOT NULL,
    uid character varying(255) NOT NULL,
    extra_data text NOT NULL,
    user_id bigint NOT NULL,
    created timestamp with time zone NOT NULL,
    modified timestamp with time zone NOT NULL
);
CREATE SEQUENCE social_auth_usersocialauth_id_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;
ALTER SEQUENCE social_auth_usersocialauth_id_seq OWNED BY social_auth_usersocialauth.id;
ALTER TABLE ONLY app_config ALTER COLUMN id SET DEFAULT nextval('app_config_id_seq'::regclass);
ALTER TABLE ONLY app_gateway ALTER COLUMN id SET DEFAULT nextval('app_gateway_id_seq'::regclass);
ALTER TABLE ONLY app_user ALTER COLUMN id SET DEFAULT nextval('app_user_id_seq'::regclass);
ALTER TABLE ONLY social_auth_usersocialauth ALTER COLUMN id SET DEFAULT nextval('social_auth_usersocialauth_id_seq'::regclass);
ALTER TABLE ONLY app_config
    ADD CONSTRAINT app_config_pkey PRIMARY KEY (id);
ALTER TABLE ONLY app_gateway
    ADD CONSTRAINT app_gateway_pkey PRIMARY KEY (id);
ALTER TABLE ONLY app_user
    ADD CONSTRAINT app_user_pkey PRIMARY KEY (id);
ALTER TABLE ONLY app_user
    ADD CONSTRAINT app_user_username_key UNIQUE (username);
ALTER TABLE ONLY social_auth_usersocialauth
    ADD CONSTRAINT social_auth_usersocialauth_pkey PRIMARY KEY (id);
ALTER TABLE ONLY social_auth_usersocialauth
    ADD CONSTRAINT social_auth_usersocialauth_provider_uid_e6b5e668_uniq UNIQUE (provider, uid);
CREATE INDEX app_config_user_id_d57b9b3f ON app_config USING btree (user_id);
CREATE INDEX app_user_active_config_id_ab919592 ON app_user USING btree (active_config_id);
CREATE INDEX app_user_username_9d6296ff_like ON app_user USING btree (username varchar_pattern_ops);
CREATE INDEX social_auth_usersocialauth_uid_796e51dc ON social_auth_usersocialauth USING btree (uid);
CREATE INDEX social_auth_usersocialauth_uid_796e51dc_like ON social_auth_usersocialauth USING btree (uid varchar_pattern_ops);
CREATE INDEX social_auth_usersocialauth_user_id_17d28448 ON social_auth_usersocialauth USING btree (user_id);
ALTER TABLE ONLY app_config
    ADD CONSTRAINT app_config_user_id_d57b9b3f_fk_app_user_id FOREIGN KEY (user_id) REFERENCES app_user(id) DEFERRABLE INITIALLY DEFERRED;
ALTER TABLE ONLY app_user
    ADD CONSTRAINT app_user_active_config_id_ab919592_fk_app_config_id FOREIGN KEY (active_config_id) REFERENCES app_config(id) DEFERRABLE INITIALLY DEFERRED;
ALTER TABLE ONLY social_auth_usersocialauth
    ADD CONSTRAINT social_auth_usersocialauth_user_id_17d28448_fk_app_user_id FOREIGN KEY (user_id) REFERENCES app_user(id) DEFERRABLE INITIALLY DEFERRED;
